mod mcp;
use clap::{Parser, Subcommand};
use humble_redeemer_core::{ipc, model::*, privacy::safe_text};
use serde_json::json;

#[derive(Parser)]
#[command(version, about = "Private local controls for Humble Redeemer")]
struct Args {
    #[arg(long, global = true)]
    demo: bool,
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Action,
}
#[derive(Subcommand)]
enum Action {
    Psn {
        #[command(subcommand)]
        command: PsnAction,
    },
    Status,
    Worker,
    Mcp,
    Sync,
    Ownership {
        #[arg(long, value_delimiter = ',', required = true)]
        apps: Vec<u32>,
    },
    Connect {
        #[arg(value_parser=["humble","steam"])]
        provider: String,
        #[arg(long,value_parser=["firefox","chrome"])]
        browser: Option<String>,
    },
    Disconnect {
        #[arg(value_parser=["humble","steam"])]
        provider: String,
    },
    Library {
        #[arg(long, default_value = "")]
        search: String,
        #[arg(long)]
        choice_only: bool,
        #[arg(long)]
        eligible_only: bool,
    },
    Choices,
    Plan {
        #[arg(long, value_delimiter = ',')]
        games: Vec<String>,
        #[arg(long, value_delimiter = ',')]
        choices: Vec<String>,
        #[arg(long)]
        all: bool,
        #[arg(long)]
        allow_reveal: bool,
    },
    Batch {
        #[command(subcommand)]
        command: BatchAction,
    },
    Import {
        path: String,
    },
    Export {
        path: String,
        #[arg(long)]
        include_keys: bool,
    },
    Driver {
        #[arg(value_parser=["firefox","chrome"])]
        browser: String,
    },
    Retry {
        game_id: String,
    },
    Quit {
        #[arg(long)]
        pause: bool,
    },
}
#[derive(Subcommand)]
enum PsnAction {
    /// Save category preferences and per-offer exclusions; does not claim anything.
    Preferences {
        #[arg(long, value_delimiter = ',', required = true)]
        categories: Vec<String>,
        #[arg(long, value_delimiter = ',')]
        exclude: Vec<String>,
    },
    /// Preview matching unrecorded offers without opening a page or claiming.
    Matching,
    Track {
        #[arg(long)]
        url: String,
        #[arg(long)]
        title: String,
        #[arg(long, default_value = "unknown")]
        category: String,
    },
    Offers,
    Report,
    Refresh,
    Configure {
        #[arg(long)]
        region: String,
        #[arg(long)]
        notifications: bool,
    },
    Plan {
        #[arg(long, value_delimiter = ',', required = true)]
        offers: Vec<String>,
    },
    Open {
        checklist_id: String,
        offer_id: String,
    },
    /// Import observations from a user-requested assisted browser session.
    RecordObservations {
        checklist_id: String,
        path: std::path::PathBuf,
    },
}
#[derive(Subcommand)]
enum BatchAction {
    Approve {
        id: String,
        #[arg(long)]
        digest: String,
    },
    Start {
        id: String,
    },
    Pause {
        id: String,
    },
    Resume {
        id: String,
    },
    Cancel {
        id: String,
    },
}
#[tokio::main]
async fn main() {
    if let Err(error) = run(Args::parse()).await {
        eprintln!("{}", json!({"error":safe_text(&error.to_string())}));
        std::process::exit(1);
    }
}
async fn run(args: Args) -> anyhow::Result<()> {
    if matches!(args.command, Action::Worker) {
        return ipc::serve(args.demo).await;
    }
    if matches!(args.command, Action::Mcp) {
        return mcp::serve(args.demo).await;
    }
    if !matches!(args.command, Action::Quit { .. }) {
        ipc::ensure_worker(args.demo).await?;
    }
    let command = match args.command {
        Action::Psn { ref command } => match command {
            PsnAction::Track {
                url,
                title,
                category,
            } => Command::Psn {
                command: humble_redeemer_core::psn::Command::Track {
                    url: url.clone(),
                    title: title.clone(),
                    category: serde_json::from_value(json!(category))?,
                },
            },
            PsnAction::Offers | PsnAction::Report | PsnAction::Matching => Command::Snapshot,
            PsnAction::Preferences {
                categories,
                exclude,
            } => Command::Psn {
                command: humble_redeemer_core::psn::Command::SetClaimPreferences {
                    preferences: humble_redeemer_core::psn::preferences::Preferences {
                        categories: categories
                            .iter()
                            .map(|c| serde_json::from_value(json!(c)))
                            .collect::<Result<Vec<_>, _>>()?,
                        excluded_offers: exclude.clone(),
                    },
                },
            },
            PsnAction::Refresh => Command::Psn {
                command: humble_redeemer_core::psn::Command::Refresh,
            },
            PsnAction::Configure {
                region,
                notifications,
            } => Command::Psn {
                command: humble_redeemer_core::psn::Command::Configure {
                    region: region.clone(),
                    notifications: *notifications,
                },
            },
            PsnAction::Plan { offers } => Command::Psn {
                command: humble_redeemer_core::psn::Command::Plan {
                    offer_ids: offers.clone(),
                },
            },
            PsnAction::Open {
                checklist_id,
                offer_id,
            } => Command::Psn {
                command: humble_redeemer_core::psn::Command::Open {
                    checklist_id: checklist_id.clone(),
                    offer_id: offer_id.clone(),
                },
            },
            PsnAction::RecordObservations { checklist_id, path } => {
                if std::fs::metadata(path)?.len() > 512_000 {
                    anyhow::bail!("Observation report is too large");
                }
                let bytes = std::fs::read(path)?;
                Command::Psn {
                    command: humble_redeemer_core::psn::Command::RecordObservations {
                        checklist_id: checklist_id.clone(),
                        observations: serde_json::from_slice(&bytes)?,
                    },
                }
            }
        },
        Action::Status | Action::Library { .. } | Action::Choices => Command::Snapshot,
        Action::Connect {
            ref provider,
            ref browser,
        } => Command::Connect {
            provider: parse_provider(provider),
            browser: browser.as_deref().map(parse_browser),
        },
        Action::Disconnect { ref provider } => Command::Disconnect {
            provider: parse_provider(provider),
        },
        Action::Sync => Command::Sync,
        Action::Ownership { ref apps } => Command::Ownership {
            app_ids: apps.clone(),
        },
        Action::Plan {
            ref games,
            ref choices,
            all,
            allow_reveal,
        } => {
            let ids = if all {
                let snapshot: Snapshot =
                    serde_json::from_value(ipc::request(args.demo, Command::Snapshot).await?)?;
                snapshot
                    .games
                    .into_iter()
                    .filter(|g| g.outcome.eligible())
                    .map(|g| g.id)
                    .collect()
            } else {
                games.clone()
            };
            Command::Plan {
                game_ids: ids,
                choice_ids: choices.clone(),
                allow_reveal,
            }
        }
        Action::Batch { ref command } => match command {
            BatchAction::Approve { id, digest } => Command::Approve {
                batch_id: id.clone(),
                digest: digest.clone(),
            },
            BatchAction::Start { id } => Command::Start {
                batch_id: id.clone(),
            },
            BatchAction::Pause { id } => Command::Pause {
                batch_id: id.clone(),
            },
            BatchAction::Resume { id } => Command::Resume {
                batch_id: id.clone(),
            },
            BatchAction::Cancel { id } => Command::Cancel {
                batch_id: id.clone(),
            },
        },
        Action::Import { ref path } => Command::Import { path: path.clone() },
        Action::Export {
            ref path,
            include_keys,
        } => Command::Export {
            path: path.clone(),
            include_keys,
        },
        Action::Driver { ref browser } => Command::InstallDriver {
            browser: parse_browser(browser),
        },
        Action::Retry { ref game_id } => Command::Retry {
            game_id: game_id.clone(),
        },
        Action::Quit { pause } => Command::Shutdown { pause },
        Action::Worker | Action::Mcp => unreachable!(),
    };
    let mut value = ipc::request(args.demo, command).await?;
    match args.command {
        Action::Psn {
            command: PsnAction::Matching,
        } => {
            let state: humble_redeemer_core::psn::State =
                serde_json::from_value(value["psn"].clone())?;
            value = json!({"offer_ids":state.matching_offer_ids(),"preferences":state.config.claim_preferences});
        }
        Action::Psn { .. } => value = value["psn"].clone(),
        Action::Library {
            search,
            choice_only,
            eligible_only,
        } => {
            let snapshot: Snapshot = serde_json::from_value(value)?;
            let games = snapshot
                .games
                .into_iter()
                .filter(|g| g.matches_library_query(&search, eligible_only, choice_only))
                .collect::<Vec<_>>();
            value = json!({"games":games});
        }
        Action::Choices => value = json!({"choices":value["choices"]}),
        _ => {}
    }
    println!(
        "{}",
        if args.json {
            serde_json::to_string(&value)?
        } else {
            serde_json::to_string_pretty(&value)?
        }
    );
    Ok(())
}
fn parse_provider(value: &str) -> Provider {
    if value == "steam" {
        Provider::Steam
    } else {
        Provider::Humble
    }
}
fn parse_browser(value: &str) -> BrowserKind {
    if value == "chrome" {
        BrowserKind::Chrome
    } else {
        BrowserKind::Firefox
    }
}
