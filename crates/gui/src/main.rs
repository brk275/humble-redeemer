#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod design;
mod login;
mod psn_ui;
mod psn_view;
use eframe::egui::{self, Color32, RichText, Vec2};
use humble_redeemer_core::{ipc, model::*, privacy::safe_text};
use serde_json::Value;
use std::{
    collections::HashSet,
    sync::mpsc,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const ACCENT: Color32 = Color32::from_rgb(255, 139, 98);
const MUTED: Color32 = Color32::from_rgb(168, 168, 182);
#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Psn,
    Overview,
    Library,
    Choice,
    Review,
    Queue,
    Results,
    Settings,
}
impl Page {
    fn name(self) -> &'static str {
        match self {
            Self::Psn => "PlayStation",
            Self::Overview => "Overview",
            Self::Library => "Library",
            Self::Choice => "Humble Choice",
            Self::Review => "Review batch",
            Self::Queue => "Active queue",
            Self::Results => "Results",
            Self::Settings => "Settings",
        }
    }
}
struct App {
    psn: psn_ui::UiState,
    demo: bool,
    page: Page,
    snapshot: Option<Snapshot>,
    selected: HashSet<String>,
    choice_selected: HashSet<String>,
    search: String,
    only_eligible: bool,
    only_claimed_choice: bool,
    allow_reveal: bool,
    review: Option<Batch>,
    rx: Option<mpsc::Receiver<Result<Value, String>>>,
    last_poll: Instant,
    error: String,
    busy: String,
    browser: Option<BrowserKind>,
    show_key: Option<(String, Zeroizing<String>, Instant)>,
    export_keys: bool,
    smoke: bool,
    frames: usize,
    smoke_started: Instant,
    quit_after_response: bool,
    login: Option<login::Login>,
    login_requested: Option<Provider>,
    login_rect: egui::Rect,
    login_fixture: bool,
    dismissed_logins: HashSet<Provider>,
    #[cfg(target_os = "macos")]
    native_menu: Option<muda::Menu>,
}
impl App {
    fn new(demo: bool, smoke: bool) -> Self {
        Self {
            psn: psn_ui::UiState::default(),
            demo,
            page: Page::Overview,
            snapshot: None,
            selected: HashSet::new(),
            choice_selected: HashSet::new(),
            search: String::new(),
            only_eligible: false,
            only_claimed_choice: false,
            allow_reveal: false,
            review: None,
            rx: None,
            last_poll: Instant::now() - Duration::from_secs(10),
            error: String::new(),
            busy: String::new(),
            browser: None,
            show_key: None,
            export_keys: false,
            smoke,
            frames: 0,
            smoke_started: Instant::now(),
            quit_after_response: false,
            login: None,
            login_requested: None,
            login_rect: egui::Rect::NOTHING,
            login_fixture: false,
            dismissed_logins: HashSet::new(),
            #[cfg(target_os = "macos")]
            native_menu: None,
        }
    }
    fn dispatch(&mut self, command: Command, label: &str) {
        if self.rx.is_some() {
            return;
        }
        if !matches!(command, Command::Snapshot) {
            self.error.clear();
        }
        self.busy = label.into();
        let (tx, rx) = mpsc::channel();
        let demo = self.demo;
        std::thread::spawn(move || {
            let result =
                ipc::blocking_request(demo, command).map_err(|e| safe_text(&e.to_string()));
            let _ = tx.send(result);
        });
        self.rx = Some(rx);
    }
    fn approve_start(&mut self, batch: Batch) {
        if self.rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let demo = self.demo;
        self.busy = "Starting approved batch…".into();
        std::thread::spawn(move || {
            let result = (|| {
                if !batch.approved {
                    ipc::blocking_request(
                        demo,
                        Command::Approve {
                            batch_id: batch.id.clone(),
                            digest: batch.digest,
                        },
                    )?;
                }
                ipc::blocking_request(demo, Command::Start { batch_id: batch.id })
            })()
            .map_err(|e: anyhow::Error| safe_text(&e.to_string()));
            let _ = tx.send(result);
        });
        self.rx = Some(rx);
    }
    fn receive(&mut self) {
        let result = self.rx.as_ref().and_then(|rx| match rx.try_recv() {
            Ok(reply)=>Some(reply),
            Err(mpsc::TryRecvError::Empty)=>None,
            Err(mpsc::TryRecvError::Disconnected)=>Some(Err("The request ended without a reply. Check the queue and results before trying again.".into())),
        });
        if let Some(result) = result {
            self.rx = None;
            self.busy.clear();
            self.last_poll = Instant::now();
            match result {
                Ok(value) if value.get("psn_catalog_imported").is_some() => {
                    if let Some(url) = value["psn_catalog_imported"].as_str() {
                        self.psn.catalog_seen.insert(url.to_owned());
                    }
                    self.psn.catalog_next = value["has_next"].as_bool().unwrap_or(false);
                    self.psn.catalog_pending = false;
                    self.psn.catalog_candidate = None;
                }
                Ok(value) if value.get("psn_claim_permit").is_some() => {
                    if let Some(view) = self.psn.view.as_ref()
                        && value["request_id"].as_str() == Some(view.request.id.as_str())
                        && let Some(mode) = value["psn_claim_permit"].as_str()
                        && matches!(mode, "offer" | "checkout")
                    {
                        let title = self
                            .snapshot
                            .as_ref()
                            .and_then(|s| {
                                s.psn.offers.iter().find(|o| o.id == view.request.offer_id)
                            })
                            .map(|o| o.title.as_str())
                            .unwrap_or("");
                        if view.bridge(mode, title).is_err() {
                            self.error="The claim action could not be delivered; inspect Sony before retrying".into();
                        }
                    }
                }
                Ok(value) if value["psn_browser_session"] == true => {
                    if let Some(request) = self
                        .snapshot
                        .as_ref()
                        .and_then(|s| s.psn.open_request.clone())
                        .filter(|r| value["request_id"].as_str() == Some(r.id.as_str()))
                    {
                        self.psn.pending = Some((
                            request,
                            value["cookies"].as_array().cloned().unwrap_or_default(),
                        ));
                    }
                }
                Ok(value) if value.get("digest").is_some() => {
                    match serde_json::from_value::<Batch>(value) {
                        Ok(batch) => {
                            self.review = Some(batch);
                            self.page = Page::Review;
                        }
                        Err(_) => self.error = "Invalid batch response".into(),
                    }
                }
                Ok(value) if value.get("key").is_some() => {
                    if let Some(key) = value["key"].as_str() {
                        self.show_key = Some((
                            "Private product key".into(),
                            Zeroizing::new(key.into()),
                            Instant::now(),
                        ));
                    }
                }
                Ok(value)
                    if value
                        .get("version")
                        .and_then(Value::as_str)
                        .is_some_and(|v| v != env!("CARGO_PKG_VERSION")) =>
                {
                    self.error="A different version of the worker is running. Use Quit and pause in the previous version, then reopen this app.".into();
                    self.snapshot = None;
                }
                Ok(value) => match serde_json::from_value::<Snapshot>(value) {
                    Ok(mut snapshot) => {
                        snapshot.psn.reconcile_history();
                        // Older workers retain the last command error after the page closes.
                        if snapshot.message
                            == "Finish or close the current PlayStation page before opening another item"
                        {
                            snapshot.message = if snapshot.psn.open_request.is_some() {
                                "PlayStation page open."
                            } else {
                                "PlayStation page closed."
                            }
                            .into();
                        }
                        if let Some(review) = &mut self.review
                            && let Some(current) =
                                snapshot.batches.iter().find(|b| b.id == review.id)
                        {
                            *review = current.clone();
                        } else if self.review.is_none() {
                            self.review = snapshot
                                .batches
                                .iter()
                                .rev()
                                .find(|b| b.state == "review")
                                .cloned();
                        }
                        if self
                            .snapshot
                            .as_ref()
                            .is_some_and(|s| s.psn.config.region != snapshot.psn.config.region)
                        {
                            self.psn.clear_session();
                        }
                        self.snapshot = Some(snapshot);
                    }
                    Err(_) => self.error = "Invalid worker response".into(),
                },
                Err(error) => {
                    if self.psn.catalog && self.psn.catalog_pending {
                        self.psn.catalog_failed = true;
                        self.psn.catalog_pending = false;
                    }
                    if let Some(login) = &mut self.login
                        && login.submitted
                    {
                        login.handoff_failed(&error);
                    }
                    self.error = error;
                }
            }
        }
    }
    fn refresh(&mut self) {
        self.dispatch(
            Command::Snapshot,
            if self.snapshot.is_none() {
                "Opening your private library…"
            } else {
                "Refreshing…"
            },
        )
    }
    fn plan(&mut self) {
        self.dispatch(
            Command::Plan {
                game_ids: self.selected.iter().cloned().collect(),
                choice_ids: self.choice_selected.iter().cloned().collect(),
                allow_reveal: self.allow_reveal,
            },
            "Preparing batch review…",
        )
    }
    fn render(&mut self, ctx: &egui::Context) {
        design::sidebar(ctx, &mut self.page);
        let message = self.snapshot.as_ref().map_or("", |s| s.message.as_str());
        if self.rx.is_some()
            || (!self.demo
                && !message.is_empty()
                && !matches!(
                    message,
                    "PlayStation page closed."
                        | "PlayStation page open."
                        | "Connect your accounts to begin. Passwords stay on the providers’ own pages."
                        | "Connect your accounts to begin. Passwords stay on the providers' own pages."
                ))
        {
            egui::TopBottomPanel::bottom("status")
                .frame(egui::Frame::new().fill(design::BASE).inner_margin(10.))
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        if self.rx.is_some() {
                            ui.spinner();
                            ui.label(&self.busy);
                        } else {
                            ui.label(RichText::new(message).small().color(MUTED));
                        }
                    });
                });
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(design::BASE).inner_margin(28.))
            .show(ctx, |ui| {
                if !self.error.is_empty() {
                    egui::Frame::new()
                        .fill(Color32::from_rgb(66, 31, 38))
                        .corner_radius(8.)
                        .inner_margin(12.)
                        .show(ui, |ui| {
                            if ui.small_button("Dismiss").clicked() {
                                self.error.clear();
                            }
                            ui.label(
                                RichText::new(&self.error).color(Color32::from_rgb(255, 185, 185)),
                            );
                        });
                    ui.add_space(12.);
                }
                ui.horizontal(|ui| {
                    ui.heading(design::title(self.page.name(), 27.));
                    if self.login.is_none() && matches!(self.page, Page::Overview | Page::Library) {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add_enabled(
                                    self.rx.is_none() && self.snapshot.is_some(),
                                    egui::Button::new("Sync library"),
                                )
                                .clicked()
                            {
                                self.dispatch(Command::Sync, "Updating library…");
                            }
                        });
                    }
                });
                ui.add_space(14.);
                if self.login.is_some() {
                    self.login_panel(ui);
                    return;
                }
                match self.page {
                    Page::Overview => {
                        egui::ScrollArea::vertical().show(ui, |ui| self.overview(ui));
                    }
                    Page::Library => self.library(ui, false),
                    Page::Results => self.library(ui, true),
                    Page::Choice => self.choices(ui),
                    Page::Review => self.review(ui),
                    Page::Queue => self.queue(ui),
                    Page::Settings => {
                        egui::ScrollArea::vertical().show(ui, |ui| self.settings(ui));
                    }
                    Page::Psn => self.psn_page(ui),
                }
            });
        if self
            .show_key
            .as_ref()
            .is_some_and(|(_, _, time)| time.elapsed() > Duration::from_secs(20))
        {
            self.show_key = None;
        }
        if let Some((title, key, _)) = &self.show_key {
            let title = title.clone();
            let key = key.to_string();
            let mut close = false;
            egui::Window::new(title).collapsible(false).resizable(false).show(ctx, |ui| {
                ui.label("Visible only because you explicitly requested it. Hidden again after 20 seconds.");
                ui.add_space(12.);
                ui.monospace(&key);
                ui.horizontal(|ui| {
                    if ui.button("Copy to local clipboard").clicked() { ui.ctx().copy_text(key.clone()); }
                    if ui.button("Hide now").clicked() { close=true; }
                });
            });
            if close {
                self.show_key = None;
            }
        }
    }
    fn overview(&mut self, ui: &mut egui::Ui) {
        let Some(s) = &self.snapshot else {
            ui.spinner();
            ui.label("Opening library…");
            return;
        };
        let ready = s.games.iter().filter(|g| g.outcome.eligible()).count();
        let redeemed = s
            .games
            .iter()
            .filter(|g| g.outcome == Outcome::Redeemed)
            .count();
        let attention = s
            .games
            .iter()
            .filter(|g| {
                matches!(
                    g.outcome,
                    Outcome::UnknownOutcome
                        | Outcome::Expired
                        | Outcome::Exhausted
                        | Outcome::UsedElsewhere
                        | Outcome::PermanentFailure
                )
            })
            .count();
        let total = s.games.len();
        let running = s
            .batches
            .iter()
            .any(|b| matches!(b.state.as_str(), "running" | "cooldown"));
        let (headline, detail, action) = if running {
            (
                "Redemption in progress".into(),
                "Follow the current batch or pause it safely.",
                "View queue",
            )
        } else if total == 0 {
            (
                "Set up your library".into(),
                "Connect Humble and Steam below, then sync your games.",
                "View settings",
            )
        } else if ready == 0 {
            (
                "Library up to date".into(),
                "No keys are waiting for review.",
                "Browse library",
            )
        } else {
            (
                format!(
                    "{ready} {} to review",
                    if ready == 1 { "key" } else { "keys" }
                ),
                "Check eligible games before activating them on Steam.",
                "Review keys",
            )
        };
        if design::hero(ui, &headline, detail, action) {
            self.page = if running {
                Page::Queue
            } else if total == 0 {
                Page::Settings
            } else {
                self.search.clear();
                self.only_eligible = ready > 0;
                self.only_claimed_choice = false;
                Page::Library
            };
        }
        if let Some(t) = s.steam_retry_at.filter(|t| *t > now()) {
            ui.colored_label(
                ACCENT,
                format!("Steam cooldown · {} min remaining", (t - now() + 59) / 60),
            );
        }
        ui.add_space(12.);
        ui.columns(3, |cols| {
            for (i, (label, n, color)) in [
                ("Library items", total, design::INK),
                ("Redeemed", redeemed, design::GREEN),
                (
                    "Need attention",
                    attention,
                    Color32::from_rgb(247, 188, 118),
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let ui = &mut cols[i];
                let (rect, count) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), 65.),
                    egui::Sense::hover(),
                );
                count.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("{label} {n}"))
                });
                if i > 0 {
                    ui.painter().vline(
                        rect.left(),
                        rect.top() + 8. ..=rect.bottom() - 8.,
                        egui::Stroke::new(1_f32, design::LINE),
                    );
                }
                let x = rect.left() + 20.;
                ui.painter().text(
                    egui::pos2(x, rect.top() + 38.),
                    egui::Align2::LEFT_TOP,
                    label,
                    egui::FontId::proportional(13.),
                    MUTED,
                );
                ui.painter().text(
                    egui::pos2(x, rect.top() + 4.),
                    egui::Align2::LEFT_TOP,
                    n.to_string(),
                    egui::FontId::new(24., egui::FontFamily::Name("display".into())),
                    color,
                );
            }
        });
        let accounts = [
            (Provider::Humble, s.humble.clone()),
            (Provider::Steam, s.steam.clone()),
        ];
        let psn_region = s.psn.config.region.clone();
        design::section(ui, "Accounts");
        card(ui, |ui| {
            for (provider, c) in accounts {
                let name = if provider == Provider::Humble {
                    "Humble Bundle"
                } else {
                    "Steam"
                };
                let detail = if c.message.contains("HTTP 404") {
                    "Verification unavailable (404). Saved session kept."
                } else if c.connected {
                    if provider == Provider::Humble {
                        "Library and Choice"
                    } else {
                        "Ownership and key activation"
                    }
                } else if c.message.is_empty() {
                    "Sign in to connect your account"
                } else if c.message.contains("requires sign-in again") {
                    "Session expired. Sign in again."
                } else {
                    &c.message
                };
                if design::account(
                    ui,
                    name,
                    detail,
                    if c.signing_in { "Reconnect" } else { "Sign in" },
                    c.connected,
                    self.rx.is_none(),
                ) {
                    self.dismissed_logins.remove(&provider);
                    self.login_requested = Some(provider);
                    self.dispatch(
                        Command::Connect {
                            provider,
                            browser: None,
                        },
                        "Opening sign-in…",
                    );
                }
                ui.separator();
            }
            if !self.demo {
                let ready = self.psn.account_ready;
                if design::account(
                    ui,
                    "PlayStation",
                    if psn_region.is_empty() {
                        "Choose a store region"
                    } else if ready {
                        "Store profile detected"
                    } else {
                        "Connect to check your saved session"
                    },
                    if psn_region.is_empty() {
                        "Set region"
                    } else {
                        "Connect"
                    },
                    ready,
                    self.rx.is_none() && self.psn.request.is_none(),
                ) {
                    self.connect_psn();
                }
            }
        });
        ui.add_space(10.);
        ui.horizontal_wrapped(|ui| {
            if ui.button("Browse PlayStation offers").clicked() {
                self.page = Page::Psn;
            }
            if ui.button("View results").clicked() {
                self.page = Page::Results;
                self.only_eligible = false;
                self.only_claimed_choice = false;
                self.search.clear();
            }
        });
    }
    fn library(&mut self, ui: &mut egui::Ui, results: bool) {
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .hint_text("Search titles or source…")
                    .id(egui::Id::new("library-search"))
                    .desired_width(272.)
                    .margin(egui::Margin::symmetric(10, 7)),
            );
            ui.checkbox(&mut self.only_eligible, "Eligible only");
            ui.checkbox(&mut self.only_claimed_choice, "Claimed Choice keys")
                .on_hover_text("Claimed on Humble. Steam activation is separate.");
            if results && ui.button("Export redacted report").clicked() {
                self.export_dialog(false);
            }
        });

        ui.add_space(12.);
        let games = self
            .snapshot
            .as_ref()
            .map(|s| {
                s.games
                    .iter()
                    .filter(|g| {
                        g.matches_library_query(
                            &self.search,
                            self.only_eligible,
                            self.only_claimed_choice,
                        ) && (!results
                            || !matches!(g.outcome, Outcome::Ready | Outcome::Unrevealed))
                    })
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if !results {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Select eligible").clicked() {
                    for game in &games {
                        if game.outcome.eligible() {
                            self.selected.insert(game.id.clone());
                        }
                    }
                }
                if ui.button("Clear selection").clicked() {
                    self.selected.clear();
                }
                ui.label(RichText::new(format!("{} selected", self.selected.len())).color(ACCENT));
                if primary(
                    ui,
                    "Review selected",
                    !self.selected.is_empty() && self.rx.is_none(),
                ) {
                    self.plan();
                }
            });
            ui.checkbox(
                &mut self.allow_reveal,
                "Allow this batch to reveal unrevealed keys (removes gift-link availability)",
            );
        }
        ui.add_space(4.);
        ui.label(
            RichText::new(format!("{} matching titles", games.len()))
                .small()
                .color(MUTED),
        );
        ui.separator();
        if games.is_empty() {
            ui.add_space(30.);
            ui.label(RichText::new("No matching items yet. Connect your accounts and synchronize, or import local history in Settings.").color(MUTED));
            return;
        }
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show_rows(ui, 58., games.len(), |ui, range| {
                for index in range {
                    let game = &games[index];
                    ui.push_id(&game.id, |ui| {
                        ui.spacing_mut().item_spacing.y = 3.;
                        ui.horizontal(|ui| {
                            ui.set_min_height(50.);
                            if !results {
                                let mut checked = self.selected.contains(&game.id);
                                if ui
                                    .add_enabled(
                                        game.outcome.eligible(),
                                        egui::Checkbox::without_text(&mut checked),
                                    )
                                    .on_hover_text(format!("Select {}", game.title))
                                    .changed()
                                {
                                    if checked {
                                        self.selected.insert(game.id.clone());
                                    } else {
                                        self.selected.remove(&game.id);
                                    }
                                }
                            }
                            ui.allocate_ui_with_layout(
                                Vec2::new((ui.available_width() - 297.).max(180.), 40.),
                                egui::Layout::top_down(egui::Align::LEFT),
                                |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.add(
                                        egui::Label::new(design::title(&game.title, 14.))
                                            .truncate(),
                                    )
                                    .on_hover_text(&game.title);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&game.source).small().color(MUTED),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&game.reason);
                                },
                            );
                            ui.label(
                                RichText::new(game.outcome.label())
                                    .color(outcome_color(game.outcome)),
                            )
                            .on_hover_text(&game.reason);
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if game.has_key
                                        && ui
                                            .button("Show key")
                                            .on_hover_text(
                                                "Reveal this stored key locally for 20 seconds",
                                            )
                                            .clicked()
                                    {
                                        self.dispatch(
                                            Command::RevealKey {
                                                game_id: game.id.clone(),
                                            },
                                            "Unlocking key locally…",
                                        );
                                    }
                                },
                            );
                        });
                        ui.separator();
                    });
                }
            });
    }
    fn login_panel(&mut self, ui: &mut egui::Ui) {
        let mut cancel = false;
        let mut retry = false;
        if let Some(login) = &self.login {
            ui.horizontal(|ui| {
                ui.strong(format!("Sign in to {}", login.provider.name()));
                if ui.button("Close sign-in").clicked() {
                    cancel = true;
                }
                if ui.button("Verify sign-in again").clicked() {
                    retry = true;
                }
            });
            ui.label(RichText::new(login.provider.origin()).color(ACCENT));
            ui.label(&login.message);
            ui.label("After verification this view closes. Approved work continues without a browser window.");
            self.login_rect = ui.available_rect_before_wrap();
        }
        if retry && let Some(login) = &mut self.login {
            login.retry();
        }
        if cancel {
            if let Some(login) = &self.login {
                self.dismissed_logins.insert(login.provider);
            }
            self.login = None;
            self.login_requested = None;
        }
    }
    fn choices(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new(
                "Claiming a game on Humble and activating its key on Steam are separate steps.",
            )
            .color(MUTED),
        );
        let pending = self.snapshot.as_ref().map(|s| {
            s.games
                .iter()
                .filter(|g| g.is_claimed_choice() && g.outcome.eligible())
                .count()
        });
        card(ui, |ui| {
            ui.strong("Already claimed on Humble");
            if let Some(pending) = pending {
                ui.label(format!("{pending} eligible claimed Choice keys still need review or Steam activation. Unrevealed keys require reveal permission in the batch review."));
            } else {
                ui.label("Your library is still loading. Respond to any Keychain prompt before reviewing saved Choice keys.");
            }
            if ui
                .add_enabled(
                    pending.is_some(),
                    egui::Button::new("View claimed Choice keys awaiting Steam"),
                )
                .clicked()
            {
                self.show_claimed_choice_keys();
            }
        });
        ui.add_space(14.);
        ui.heading("Unclaimed Choice selections");
        ui.label(RichText::new("Select Steam games from existing paid entitlements. Monthly limits apply; purchases and promotional memberships are excluded.").color(MUTED));
        ui.add_space(14.);
        let choices = self
            .snapshot
            .as_ref()
            .map(|s| s.choices.clone())
            .unwrap_or_default();
        if choices.is_empty() {
            ui.label("No unclaimed eligible Choice items were found. Synchronize to check again.");
            return;
        }
        ui.horizontal(|ui| {
            ui.checkbox(
                &mut self.allow_reveal,
                "Allow selected claims and key reveals",
            );
            if primary(
                ui,
                "Review Choice selections",
                !self.choice_selected.is_empty() && self.rx.is_none(),
            ) {
                self.plan();
            }
        });
        ui.add_space(12.);
        egui::ScrollArea::vertical().show(ui, |ui| {
            for choice in choices {
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        let mut checked = self.choice_selected.contains(&choice.id);
                        if ui
                            .add_enabled(
                                choice.available,
                                egui::Checkbox::new(&mut checked, &choice.title),
                            )
                            .changed()
                        {
                            if checked {
                                self.choice_selected.insert(choice.id.clone());
                            } else {
                                self.choice_selected.remove(&choice.id);
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!(
                                    "{} · {} selections left",
                                    choice.month, choice.remaining
                                ))
                                .small()
                                .color(MUTED),
                            );
                        });
                    });
                });
                ui.add_space(8.);
            }
        });
    }
    fn show_claimed_choice_keys(&mut self) {
        self.page = Page::Library;
        self.only_claimed_choice = true;
        self.only_eligible = true;
        self.search.clear();
        self.selected.clear();
        self.choice_selected.clear();
    }
    fn prepare_remaining_review(&mut self, batch: &Batch) {
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        match remaining_review_command(batch, snapshot) {
            Ok(command) => self.dispatch(command, "Preparing a fresh review…"),
            Err(message) => self.error = message.into(),
        }
    }
    fn review(&mut self, ui: &mut egui::Ui) {
        let Some(batch) = self.review.clone() else {
            ui.label("Select games in Library or Humble Choice, then prepare a batch for review.");
            return;
        };
        ui.label(RichText::new("This approval covers only these selected items and the currently connected accounts.").color(MUTED));
        ui.add_space(16.);
        card(ui, |ui| {
            ui.label(
                RichText::new(format!(
                    "{} library items · {} Choice selections",
                    batch.game_ids.len(),
                    batch.choice_ids.len()
                ))
                .size(22.)
                .strong(),
            );
            ui.label(if batch.allow_reveal {
                "Key reveals and selected Choice claims are permitted for this batch."
            } else {
                "This batch uses revealed keys only."
            });
            ui.label(RichText::new("Revealing a key removes its gift-link option. Activations cannot be undone by this app.").color(Color32::from_rgb(242,193,114)));
        });
        ui.add_space(15.);
        let snapshot = self.snapshot.clone();
        egui::ScrollArea::vertical()
            .max_height(330.)
            .show(ui, |ui| {
                if let Some(snapshot) = &snapshot {
                    for id in &batch.game_ids {
                        if let Some(game) = snapshot.games.iter().find(|g| &g.id == id) {
                            ui.label(format!("• {}", game.title));
                        }
                    }
                    for id in &batch.choice_ids {
                        if let Some(choice) = snapshot.choices.iter().find(|c| &c.id == id) {
                            ui.label(format!("• {} — {}", choice.title, choice.month));
                        }
                    }
                }
            });
        ui.add_space(20.);
        ui.monospace(format!("Batch {}", batch.id));
        ui.label(RichText::new(format!("State: {}", batch.state)).color(MUTED));
        ui.add_space(12.);
        if batch.review_required {
            ui.label(RichText::new(&batch.message).color(Color32::from_rgb(242, 193, 114)));
            if primary(ui, "Prepare new review", self.rx.is_none()) {
                self.prepare_remaining_review(&batch);
            }
        }
        let can_start = !batch.review_required && (batch.state == "review" || batch.can_resume());
        let action = if batch.approved {
            "Start approved batch"
        } else {
            "Approve this batch and start"
        };
        if can_start && primary(ui, action, self.rx.is_none()) {
            self.approve_start(batch);
            self.page = Page::Queue;
        }
    }
    fn queue(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Approved batches continue in the background.").color(MUTED));
        ui.add_space(16.);
        let batches = self
            .snapshot
            .as_ref()
            .map(|s| s.batches.clone())
            .unwrap_or_default();
        if batches.is_empty() {
            ui.label("No batches yet. Select titles in your library and review a batch.");
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            for batch in batches.iter().rev() {
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("Batch {}", &batch.id[..8.min(batch.id.len())]))
                                .size(18.)
                                .strong(),
                        );
                        ui.label(RichText::new(if batch.review_required {"Needs new review"} else {&batch.state}).color(ACCENT));
                    });
                    ui.add(
                        egui::ProgressBar::new(if batch.game_ids.is_empty() {
                            0.
                        } else {
                            batch.cursor as f32 / batch.game_ids.len() as f32
                        })
                        .text(format!(
                            "{} / {} keys processed · {} / {} Choice claims",
                            batch.cursor,
                            batch.game_ids.len(),
                            batch.choice_cursor,
                            batch.choice_ids.len()
                        )),
                    );
                    if let Some(deadline) = batch.next_retry_at.filter(|t| *t > now()) {
                        ui.label(format!(
                            "Cooldown remaining: {} minutes",
                            ((deadline - now()).max(0) + 59) / 60
                        ));
                    }
                    if batch.state == "complete" && let Some(snapshot) = &self.snapshot {
                        let games: Vec<_> = snapshot.games.iter().filter(|g| batch.game_ids.contains(&g.id)).collect();
                        let redeemed = games.iter().filter(|g| g.outcome == Outcome::Redeemed).count();
                        let exhausted = games.iter().filter(|g| g.outcome == Outcome::Exhausted).count();
                        let owned = games.iter().filter(|g| g.outcome == Outcome::AlreadyOwned).count();
                        ui.label(format!("{redeemed} redeemed · {owned} already owned · {exhausted} keys exhausted · {} other results", games.len().saturating_sub(redeemed+exhausted+owned)));
                    }
                    ui.label(RichText::new(&batch.message).small().color(MUTED));
                    ui.horizontal(|ui| {
                        if ui.button("Review items").clicked() {
                            self.review = Some(batch.clone());
                            self.page = Page::Review;
                        }
                        if ["running", "cooldown"].contains(&batch.state.as_str())
                            && ui.button("Pause").clicked()
                        {
                            self.dispatch(
                                Command::Pause {
                                    batch_id: batch.id.clone(),
                                },
                                "Pausing…",
                            );
                        }
                        if batch.review_required && ui.button("Prepare new review").clicked() {
                            self.prepare_remaining_review(batch);
                        }
                        if batch.state == "paused" && batch.can_resume() && ui.button("Resume approved batch").clicked() {
                            self.dispatch(
                                Command::Resume {
                                    batch_id: batch.id.clone(),
                                },
                                "Resuming…",
                            );
                        }
                        if !["complete", "cancelled"].contains(&batch.state.as_str())
                            && ui.button("Cancel remaining items").clicked()
                        {
                            self.dispatch(
                                Command::Cancel {
                                    batch_id: batch.id.clone(),
                                },
                                "Cancelling…",
                            );
                        }
                    });
                });
                ui.add_space(12.);
            }
        });
    }
    fn settings(&mut self, ui: &mut egui::Ui) {
        ui.label(design::title("Private storage", 18.));
        ui.add_space(10.);
        card(ui, |ui| {
            let persistent = self.snapshot.as_ref().is_some_and(|s| s.persistent_vault);
            ui.label(RichText::new(if persistent{"System keyring available. Sessions and keys are encrypted at rest."}else{"Session-only vault. Unlock your system keyring before reconnecting for persistent storage."}).strong());
            ui.label(RichText::new("No telemetry. Account passwords stay on official websites. Product keys and cookies never appear in assistant tool responses.").color(MUTED));
        });
        ui.add_space(20.);
        ui.label(design::title("Browser sign-in", 18.));
        egui::ComboBox::from_label("Browser")
            .selected_text(self.browser.map(|b| b.name()).unwrap_or("Automatic"))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.browser, None, "Automatic");
                ui.selectable_value(&mut self.browser, Some(BrowserKind::Firefox), "Firefox");
                ui.selectable_value(&mut self.browser, Some(BrowserKind::Chrome), "Chrome");
            });
        ui.horizontal(|ui| {
            for browser in [BrowserKind::Firefox, BrowserKind::Chrome] {
                if ui
                    .button(format!("Provision {} driver", browser.name()))
                    .clicked()
                {
                    self.dispatch(
                        Command::InstallDriver { browser },
                        "Downloading and verifying the official driver…",
                    );
                }
            }
        });
        ui.add_space(20.);
        ui.label(design::title("History and reports", 18.));
        if ui.button("Import legacy CSV history…").clicked()
            && let Some(path) = rfd::FileDialog::new()
                .add_filter("CSV history", &["csv"])
                .pick_file()
        {
            self.dispatch(
                Command::Import {
                    path: path.to_string_lossy().into(),
                },
                "Importing history locally…",
            );
        }
        ui.label(RichText::new("Original CSV files are preserved. Ambiguous old results retain their original uncertainty.").small().color(MUTED));
        ui.checkbox(
            &mut self.export_keys,
            "Include plaintext product keys in the next local export",
        );
        if self.export_keys {
            ui.colored_label(
                Color32::from_rgb(242, 193, 114),
                "This file will contain secrets. Keep it private and out of GitHub.",
            );
        }
        if ui.button("Save CSV report…").clicked() {
            self.export_dialog(self.export_keys);
            self.export_keys = false;
        }
        ui.add_space(20.);
        ui.label(RichText::new("ASSISTANT CONNECTION").small().color(MUTED));
        ui.label("The bundled hrctl mcp command exposes local, structured controls over stdio. Approve one concrete batch at a time.");
        ui.horizontal(|ui| {
            for provider in [Provider::Humble, Provider::Steam] {
                if ui
                    .button(format!("Forget {} session", provider.name()))
                    .clicked()
                {
                    self.dispatch(
                        Command::Disconnect { provider },
                        "Forgetting local session…",
                    );
                }
            }
        });
        ui.add_space(20.);
        if ui.button("Quit worker and pause approved work").clicked() {
            self.quit_after_response = true;
            self.dispatch(Command::Shutdown { pause: true }, "Stopping worker…");
        }
    }
    fn export_dialog(&mut self, include_keys: bool) {
        if let Some(path) = rfd::FileDialog::new()
            .set_file_name(if include_keys {
                "private-key-export.csv"
            } else {
                "redemption-report.csv"
            })
            .add_filter("CSV report", &["csv"])
            .save_file()
        {
            self.dispatch(
                Command::Export {
                    path: path.to_string_lossy().into(),
                    include_keys,
                },
                "Saving local report…",
            );
        }
    }
}
impl eframe::App for App {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Dispose the child view while its native parent still exists.
        let detected_profile = self.psn.detected_profile();
        self.psn.clear_session();
        self.login = None;
        if self
            .snapshot
            .as_ref()
            .is_some_and(|s| s.psn.claim_run.active())
        {
            let _ = ipc::blocking_request(
                self.demo,
                Command::Psn {
                    command: humble_redeemer_core::psn::Command::ClaimBatch {
                        command: humble_redeemer_core::psn::claims::Command::Pause,
                    },
                },
            );
        }
        if let Some(view) = self.psn.view.take()
            && !self.psn.catalog
            && (!view.request.offer_id.is_empty() || detected_profile)
            && let Ok(cookies) = view.cookies()
        {
            let _ = ipc::blocking_request(
                self.demo,
                Command::Psn {
                    command: humble_redeemer_core::psn::Command::SaveBrowserSession {
                        request_id: view.request.id.clone(),
                        cookies,
                    },
                },
            );
        }
        #[cfg(target_os = "linux")]
        while gtk::events_pending() {
            gtk::main_iteration_do(false);
        }
    }
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        #[cfg(target_os = "linux")]
        while gtk::events_pending() {
            gtk::main_iteration_do(false);
        }
        self.receive();
        if self.psn.batch_fixture
            && self.rx.is_none()
            && self
                .snapshot
                .as_ref()
                .is_some_and(|s| s.psn.claim_run.items.is_empty())
        {
            if let Some(request) = self
                .snapshot
                .as_ref()
                .and_then(|s| s.psn.open_request.as_ref())
            {
                self.dispatch(
                    Command::Psn {
                        command: humble_redeemer_core::psn::Command::Close {
                            request_id: request.id.clone(),
                        },
                    },
                    "Closing the previous synthetic fixture…",
                );
            } else {
                self.dispatch(
                    Command::Psn {
                        command: humble_redeemer_core::psn::Command::ClaimBatch {
                            command: humble_redeemer_core::psn::claims::Command::Start {
                                offer_ids: vec!["psn-demo-0".into()],
                            },
                        },
                    },
                    "Testing the synthetic PSN claim batch…",
                );
            }
        }
        if self.psn.fixture
            && !self.psn.batch_fixture
            && self.rx.is_none()
            && self.psn.last_request.is_none()
            && let Some(state) = self.snapshot.as_ref().map(|s| &s.psn)
            && state.open_request.is_none()
        {
            if let Some(list) = state.checklists.last() {
                self.dispatch(
                    Command::Psn {
                        command: humble_redeemer_core::psn::Command::Open {
                            checklist_id: list.id.clone(),
                            offer_id: list.offer_ids[0].clone(),
                        },
                    },
                    "Opening synthetic PSN fixture…",
                );
            } else {
                self.dispatch(
                    Command::Psn {
                        command: humble_redeemer_core::psn::Command::Plan {
                            offer_ids: vec!["psn-demo-0".into()],
                        },
                    },
                    "Preparing synthetic PSN checklist…",
                );
            }
        }
        if self.psn.view.is_none()
            && let Some((request, cookies)) = self.psn.pending.take()
        {
            self.psn.request = Some(request.clone());
            self.page = Page::Psn;
            let region = self
                .snapshot
                .as_ref()
                .map(|s| s.psn.config.region.as_str())
                .unwrap_or_default();
            let opened = match self.psn.resume_view(region, &request) {
                Some(view) => Ok(view),
                None => psn_view::ManualView::new(frame, request, cookies, self.demo, self.demo),
            };
            match opened {
                Ok(view) => {
                    self.psn.view = Some(view);
                    self.psn.browser_error.clear();
                }
                Err(error) => self.psn.browser_error = safe_text(&error.to_string()),
            }
        }
        if self.rx.is_none() {
            self.poll_psn_bridge();
        }
        if self.rx.is_none()
            && self.psn.request.is_none()
            && let Some(request) = self
                .snapshot
                .as_ref()
                .and_then(|s| s.psn.open_request.clone())
            && self.psn.last_request.as_deref() != Some(&request.id)
        {
            self.psn.last_request = Some(request.id.clone());
            self.page = Page::Psn;
            self.dispatch(
                Command::Psn {
                    command: humble_redeemer_core::psn::Command::BrowserSession {
                        request_id: request.id,
                    },
                },
                "Opening your private PlayStation window…",
            );
        }
        if self.quit_after_response && self.rx.is_none() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if self.rx.is_none() && self.last_poll.elapsed() > Duration::from_secs(3) {
            self.refresh();
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
            if self.page == Page::Psn {
                ctx.memory_mut(|m| m.request_focus(egui::Id::new("psn-search")));
            } else {
                self.page = Page::Library;
                ctx.memory_mut(|m| m.request_focus(egui::Id::new("library-search")));
            }
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::R)) {
            self.dispatch(
                if self.page == Page::Psn {
                    Command::Psn {
                        command: humble_redeemer_core::psn::Command::Refresh,
                    }
                } else {
                    Command::Sync
                },
                "Refreshing…",
            );
        }
        if self.login.is_none()
            && let Some(provider) = self.login_requested.take()
        {
            match login::Login::new(frame, provider, self.demo, self.login_fixture) {
                Ok(login) => self.login = Some(login),
                Err(error) => self.error = safe_text(&error.to_string()),
            }
        }
        if let Some(snapshot) = &self.snapshot {
            if self.login.is_none()
                && !self.demo
                && self.page != Page::Psn
                && self.psn.view.is_none()
            {
                for (provider, connection) in [
                    (Provider::Humble, &snapshot.humble),
                    (Provider::Steam, &snapshot.steam),
                ] {
                    if connection.native_login
                        && connection.signing_in
                        && !self.dismissed_logins.contains(&provider)
                    {
                        self.login_requested = Some(provider);
                        break;
                    }
                }
            }
            if self.login.as_ref().is_some_and(|login| {
                !login.fixture_mode()
                    && if login.provider == Provider::Humble {
                        snapshot.humble.connected
                    } else {
                        snapshot.steam.connected
                    }
            }) {
                self.login = None;
            }
        }
        if let Some(login) = &mut self.login
            && let Some(command) = login.poll(self.rx.is_none())
        {
            self.dispatch(command, "Verifying background session…");
        }
        self.render(ctx);
        if let Some(login) = &self.login {
            login.layout(self.login_rect, !self.login_rect.is_negative());
        }
        if let Some(view) = &self.psn.view {
            view.layout(
                self.psn.rect.unwrap_or(egui::Rect::NOTHING),
                self.page == Page::Psn
                    && self.login.is_none()
                    && self.psn.rect.is_some_and(|r| r.is_positive()),
            );
        }
        ctx.request_repaint_after(Duration::from_millis(150));
        self.frames += 1;
        if self.smoke && self.frames > 25 {
            let worker_ready = self
                .snapshot
                .as_ref()
                .is_some_and(|s| s.demo && s.humble.connected);
            if worker_ready
                && (!self.login_fixture
                    || self.login.as_ref().is_some_and(|login| login.fixture_ready))
                && (if self.psn.batch_fixture {
                    self.snapshot.as_ref().is_some_and(|s| {
                        s.psn.history.iter().any(|r| {
                            r.recorded_by == humble_redeemer_core::psn::RecordedBy::AppObserved
                                && r.outcome == humble_redeemer_core::psn::Confirmation::Claimed
                        })
                    })
                } else {
                    !self.psn.fixture || self.psn.view.as_ref().is_some_and(|view| view.loaded())
                })
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else if self.smoke_started.elapsed() > Duration::from_secs(30) {
                eprintln!("Synthetic native sign-in view did not become ready");
                if let Ok(root) = humble_redeemer_core::store::data_root(true) {
                    let diagnostics = serde_json::json!({
                        "error":safe_text(&self.error),
                        "login_message":self.login.as_ref().map(|login|safe_text(&login.message)),
                        "has_view":self.login.is_some(),
                        "worker_pending":self.rx.is_some(),
                        "snapshot_received":self.snapshot.is_some(),
                        "fixture_probe":self.login.as_ref().and_then(|login|login.fixture_diagnostics.as_ref()),
                        "psn_has_view":self.psn.view.is_some(),
                        "psn_loaded":self.psn.view.as_ref().is_some_and(|view|view.loaded()),
                        "psn_error":safe_text(&self.psn.browser_error),
                        "psn_claim_run":self.snapshot.as_ref().map(|s|&s.psn.claim_run),
                        "psn_request_received":self.psn.request.is_some(),
                    });
                    let _ = std::fs::write(
                        root.join("smoke-diagnostics.json"),
                        diagnostics.to_string(),
                    );
                }
                std::process::exit(2);
            }
        }
    }
}
fn remaining_review_command(batch: &Batch, snapshot: &Snapshot) -> Result<Command, &'static str> {
    let game_ids: Vec<_> = batch
        .game_ids
        .iter()
        .skip(batch.cursor)
        .filter(|id| {
            snapshot
                .games
                .iter()
                .any(|g| &g.id == *id && g.outcome.eligible())
        })
        .cloned()
        .collect();
    let choice_ids: Vec<_> = batch
        .choice_ids
        .iter()
        .skip(batch.choice_cursor)
        .filter(|id| snapshot.choices.iter().any(|c| &c.id == *id && c.available))
        .cloned()
        .collect();
    if game_ids.is_empty() && choice_ids.is_empty() {
        return Err(
            "No remaining items can be planned automatically. Review individual results in Library.",
        );
    }
    Ok(Command::Plan {
        game_ids,
        choice_ids,
        allow_reveal: batch.allow_reveal,
    })
}
fn card<R>(ui: &mut egui::Ui, body: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(design::PANEL)
        .stroke(egui::Stroke::new(1_f32, design::LINE))
        .corner_radius(10.)
        .inner_margin(16.)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            body(ui)
        })
        .inner
}
fn primary(ui: &mut egui::Ui, text: &str, enabled: bool) -> bool {
    ui.add_enabled(
        enabled,
        egui::Button::new(design::title(text, 14.).color(if enabled {
            design::BASE
        } else {
            design::INK
        }))
        .fill(ACCENT)
        .min_size(Vec2::new(140., 32.)),
    )
    .clicked()
}
fn outcome_color(outcome: Outcome) -> Color32 {
    match outcome {
        Outcome::Redeemed | Outcome::Ready => design::GREEN,
        Outcome::Expired | Outcome::UsedElsewhere | Outcome::PermanentFailure => {
            Color32::from_rgb(246, 143, 153)
        }
        Outcome::UnknownOutcome | Outcome::Exhausted | Outcome::RateLimited => {
            Color32::from_rgb(242, 193, 114)
        }
        _ => MUTED,
    }
}
#[cfg(target_os = "macos")]
fn install_edit_menu() -> muda::Menu {
    use muda::{Menu, PredefinedMenuItem, Submenu};
    let menu = Menu::new();
    if let Ok(application) =
        Submenu::with_items("Humble Redeemer", true, &[&PredefinedMenuItem::quit(None)])
    {
        let _ = menu.append(&application);
    }
    if let Ok(edit) = Submenu::with_items(
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(None),
            &PredefinedMenuItem::redo(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::cut(None),
            &PredefinedMenuItem::copy(None),
            &PredefinedMenuItem::paste(None),
            &PredefinedMenuItem::select_all(None),
        ],
    ) {
        let _ = menu.append(&edit);
    }
    menu.init_for_nsapp();
    menu
}
fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();
    let smoke = args.iter().any(|a| a == "--smoke-test");
    let login_fixture = args.iter().any(|a| a == "--login-demo");
    let psn_claim_fixture = args.iter().any(|a| a == "--psn-claims-demo");
    let psn_fixture = psn_claim_fixture || args.iter().any(|a| a == "--psn-demo");
    // Legacy test launchers must never fall through to a live profile.
    if !smoke && (login_fixture || psn_fixture || args.iter().any(|a| a == "--demo")) {
        eprintln!("The standalone test profile has been retired.");
        return Ok(());
    }
    let demo = smoke;
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1200., 820.])
        .with_min_inner_size([900., 650.]);
    if smoke {
        viewport = viewport
            .with_active(false)
            .with_position(egui::pos2(-10000., -10000.));
    }
    #[cfg(target_os = "linux")]
    gtk::gdk::set_allowed_backends("x11");
    #[cfg(target_os = "linux")]
    gtk::init().map_err(|error| eframe::Error::AppCreation(Box::new(error)))?;
    #[cfg(target_os = "linux")]
    winit::platform::x11::register_xlib_error_hook(Box::new(|_, error| {
        // Wry's official winit integration handles this queued GLXBadWindow
        // error from WebKit's shared X11 connection the same way:
        // https://github.com/tauri-apps/wry/blob/dev/examples/winit.rs
        // SAFETY: winit supplies a valid XErrorEvent for this callback.
        unsafe { (*(error.cast::<x11_dl::xlib::XErrorEvent>())).error_code == 170 }
    }));
    eframe::run_native(
        "Humble Redeemer",
        eframe::NativeOptions {
            // Direct3D also supports the software adapter on remote desktops
            // whose system OpenGL implementation is limited to version 1.1.
            #[cfg(windows)]
            renderer: eframe::Renderer::Wgpu,
            viewport,
            #[cfg(target_os = "linux")]
            event_loop_builder: Some(Box::new(|builder| {
                use winit::platform::x11::EventLoopBuilderExtX11;
                builder.with_x11();
            })),
            ..Default::default()
        },
        Box::new(move |cc| {
            design::setup(&cc.egui_ctx);
            let mut app = App::new(demo, smoke);
            if psn_fixture {
                app.psn.fixture = true;
                app.psn.batch_fixture = psn_claim_fixture;
                app.page = Page::Psn;
            }
            #[cfg(target_os = "macos")]
            {
                app.native_menu = Some(install_edit_menu());
            }
            if login_fixture {
                app.login_fixture = true;
                app.login_requested = Some(Provider::Humble);
            }
            Ok(Box::new(app))
        }),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lost_worker_reply_releases_busy_state() {
        let mut app = App::new(true, false);
        let (tx, rx) = mpsc::channel();
        app.rx = Some(rx);
        drop(tx);
        app.receive();
        assert!(app.rx.is_none() && app.error.contains("without a reply"));
    }
    #[test]
    fn stale_batch_screens_offer_review_instead_of_resume_or_expired_cooldown() {
        let directory = tempfile::tempdir().unwrap();
        let engine = humble_redeemer_core::engine::Engine::new(
            humble_redeemer_core::store::Store::open(directory.path().into(), true).unwrap(),
            true,
        )
        .unwrap();
        let mut batch = engine.plan(vec!["demo-0".into()], vec![], false).unwrap();
        batch.state = "paused".into();
        batch.approved = true;
        batch.review_required = true;
        batch.next_retry_at = Some(now() - 60);
        batch.message = "Prepare a new review for the remaining items.".into();
        let mut snapshot = engine.snapshot().unwrap();
        snapshot.batches = vec![batch.clone()];
        let mut app = App::new(true, false);
        app.snapshot = Some(snapshot);
        app.review = Some(batch);
        let ctx = egui::Context::default();
        design::setup(&ctx);
        fn append_text(shape: &egui::epaint::Shape, text: &mut String) {
            match shape {
                egui::epaint::Shape::Text(t) => text.push_str(&t.galley.job.text),
                egui::epaint::Shape::Vec(shapes) => {
                    for shape in shapes {
                        append_text(shape, text);
                    }
                }
                _ => {}
            }
        }
        for page in [Page::Queue, Page::Review] {
            app.page = page;
            let output = ctx.run(egui::RawInput::default(), |ctx| app.render(ctx));
            let mut text = String::new();
            for shape in &output.shapes {
                append_text(&shape.shape, &mut text);
            }
            assert!(text.contains("Prepare new review"));
            assert!(!text.contains("Resume approved batch"));
            assert!(!text.contains("Start approved batch"));
            assert!(!text.contains("Cooldown remaining"));
        }
        assert!(app.rx.is_none());
    }
    #[test]
    fn fresh_review_contains_only_remaining_eligible_items_without_approval() {
        let directory = tempfile::tempdir().unwrap();
        let engine = humble_redeemer_core::engine::Engine::new(
            humble_redeemer_core::store::Store::open(directory.path().into(), true).unwrap(),
            true,
        )
        .unwrap();
        let mut batch = engine
            .plan(vec!["demo-0".into(), "demo-1".into()], vec![], true)
            .unwrap();
        batch.cursor = 1;
        batch.approved = true;
        batch.state = "paused".into();
        batch.review_required = true;
        assert!(!batch.can_resume());
        let snapshot = engine.snapshot().unwrap();
        let Command::Plan {
            game_ids,
            choice_ids,
            allow_reveal,
        } = remaining_review_command(&batch, &snapshot).unwrap()
        else {
            panic!("Only planning is permitted")
        };
        assert_eq!(game_ids, vec!["demo-1"]);
        assert!(choice_ids.is_empty());
        assert!(allow_reveal);
        let replacement = engine.plan(game_ids, choice_ids, allow_reveal).unwrap();
        assert!(!replacement.approved);
        assert_eq!(replacement.state, "review");
        batch.cursor = 2;
        assert!(remaining_review_command(&batch, &snapshot).is_err());
    }
    #[test]
    fn claimed_choice_navigation_does_not_select_or_approve_any_games() {
        let mut app = App::new(true, false);
        app.search = "previous search".into();
        app.selected.insert("previous-library-selection".into());
        app.choice_selected
            .insert("previous-choice-selection".into());
        app.show_claimed_choice_keys();
        assert!(matches!(app.page, Page::Library));
        assert!(app.only_claimed_choice && app.only_eligible);
        assert!(app.search.is_empty() && app.selected.is_empty() && app.choice_selected.is_empty());
        assert!(app.rx.is_none() && app.review.is_none());
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn glib_string_iterator_backport() {
        use gtk::glib::variant::ToVariant;
        let value = vec!["first", "middle", "last"].to_variant();
        let mut iter = value.array_iter_str().unwrap();
        assert_eq!(iter.next(), Some("first"));
        assert_eq!(iter.next_back(), Some("last"));
        assert_eq!(iter.last(), Some("middle"));
    }
    #[test]
    fn every_screen_renders_without_network_or_credentials() {
        let ctx = egui::Context::default();
        design::setup(&ctx);
        let mut app = App::new(true, false);
        let directory = tempfile::tempdir().unwrap();
        let engine = humble_redeemer_core::engine::Engine::new(
            humble_redeemer_core::store::Store::open(directory.path().into(), true).unwrap(),
            true,
        )
        .unwrap();
        app.snapshot = Some(engine.snapshot().unwrap());
        for page in [
            Page::Overview,
            Page::Library,
            Page::Choice,
            Page::Psn,
            Page::Review,
            Page::Queue,
            Page::Results,
            Page::Settings,
        ] {
            app.page = page;
            for width in [900., 1200.] {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::new(width, 650.),
                    )),
                    ..Default::default()
                };
                let output = ctx.run(input, |ctx| app.render(ctx));
                assert!(!output.shapes.is_empty());
            }
        }
    }
}
