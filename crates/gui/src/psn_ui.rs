use super::*;
use humble_redeemer_core::psn::{self, Category, Confirmation, OpenRequest};
#[derive(Default)]
pub struct UiState {
    pub policy: psn::preferences::Preferences,
    pub region: String,
    pub notifications: bool,
    pub settings_loaded: bool,
    pub selected: HashSet<String>,
    pub search: String,
    pub category: Option<Category>,
    pub platform: String,
    pub unclaimed: bool,
    pub expiring: bool,
    pub view: Option<psn_view::ManualView>,
    pub request: Option<OpenRequest>,
    pub pending: Option<(OpenRequest, Vec<Value>)>,
    pub last_request: Option<String>,
    pub rect: Option<egui::Rect>,
    pub browser_error: String,
    pub fixture: bool,
    pub batch_fixture: bool,
    pub track_title: String,
    pub track_url: String,
    pub track_category: Option<Category>,
    pub catalog: bool,
    pub catalog_seen: HashSet<String>,
    pub catalog_next: bool,
    pub catalog_candidate: Option<String>,
    pub catalog_pending: bool,
    pub catalog_failed: bool,
    pub review_claims: bool,
    pub account_ready: bool,
    parked: Option<(String, psn_view::ManualView)>,
    profile_seen: Option<Instant>,
}
fn claim_progress(ui: &mut egui::Ui, run: &psn::claims::Run) {
    use psn::claims::Phase;
    if !run.items.is_empty() {
        let count = |phase| run.items.iter().filter(|item| item.phase == phase).count();
        let (claimed, owned, skipped) = (
            count(Phase::Claimed),
            count(Phase::Owned),
            count(Phase::Skipped),
        );
        let done = claimed + owned + skipped;
        let total = run.items.len();
        ui.add(egui::ProgressBar::new(done as f32/total as f32).text(format!("{done} of {total} reviewed · {claimed} claimed · {owned} already owned · {skipped} skipped")));
    }
    ui.label(&run.message);
    if run.paused && run.needs_reconciliation() {
        ui.colored_label(Color32::from_rgb(242,193,114),"Submission unconfirmed. Check this exact item in your PlayStation library before reviewing another batch. It will not be retried automatically.");
    }
}
impl UiState {
    pub fn detected_profile(&self) -> bool {
        self.profile_seen.is_some()
    }
    pub fn clear_session(&mut self) {
        self.parked = None;
        self.account_ready = false;
        self.profile_seen = None;
    }
    fn park(&mut self, region: &str) {
        if let Some(mut view) = self.view.take()
            && self.account_ready
            && !self.catalog
            && !region.is_empty()
            && view.park().is_ok()
        {
            self.parked = Some((region.to_owned(), view));
        }
    }
    pub fn resume_view(
        &mut self,
        region: &str,
        request: &OpenRequest,
    ) -> Option<psn_view::ManualView> {
        if self.catalog || self.fixture {
            return None;
        }
        let (saved, mut view) = self.parked.take()?;
        if saved != region || view.navigate(request.clone()).is_err() {
            self.clear_session();
            return None;
        }
        Some(view)
    }
}
impl App {
    pub fn poll_psn_bridge(&mut self) {
        let Some(state) = self.snapshot.as_ref().map(|s| s.psn.clone()) else {
            return;
        };
        if state.claim_run.active()
            && state
                .open_request
                .as_ref()
                .is_some_and(|r| humble_redeemer_core::model::now() - r.requested_at > 120)
        {
            self.psn.browser_error="Sony did not provide a verifiable result within two minutes. Inspect its page before retrying.".into();
            self.dispatch(
                Command::Psn {
                    command: psn::Command::ClaimBatch {
                        command: psn::claims::Command::Pause,
                    },
                },
                "Pausing the unresolved PSN page…",
            );
            return;
        }
        if !self.psn.catalog
            && let Some(view) = self.psn.view.as_mut()
        {
            match state.open_request.as_ref() {
                Some(request) if request.id != view.request.id => {
                    if view.navigate(request.clone()).is_ok() {
                        self.psn.request = Some(request.clone());
                        self.psn.last_request = Some(request.id.clone());
                    }
                }
                None if !state.claim_run.items.is_empty()
                    && !state.claim_run.active()
                    && !state.claim_run.paused =>
                {
                    self.psn.park(&state.config.region);
                    self.psn.request = None;
                    return;
                }
                _ => {}
            }
        }
        let Some(view) = self.psn.view.as_mut() else {
            return;
        };
        if self.psn.catalog_next {
            let _ = view.bridge("next", "");
            self.psn.catalog_next = false;
        }
        let Some(event) = view.poll(self.psn.catalog, state.claim_run.active()) else {
            return;
        };
        if !self.psn.catalog && view.request.offer_id.is_empty() {
            if event["account_ready"] == true && view.cookies().is_ok_and(|c| !c.is_empty()) {
                // Let Sony finish setting cookies before taking a snapshot.
                if self
                    .psn
                    .profile_seen
                    .get_or_insert_with(Instant::now)
                    .elapsed()
                    < Duration::from_secs(3)
                {
                    return;
                }
                self.psn.account_ready = true;
                self.psn.profile_seen = None;
                self.finish_psn(None);
            } else {
                self.psn.profile_seen = None;
            }
            return;
        }
        if self.psn.catalog {
            if self.psn.catalog_failed {
                return;
            }
            if let Some(value) = event.get("catalog")
                && let Ok(page) = serde_json::from_value::<psn::catalog::Page>(value.clone())
                && !self
                    .psn
                    .catalog_seen
                    .contains(&psn::catalog::packs_url(&state.config.region, page.page))
            {
                let candidate = value.to_string();
                if self.psn.catalog_candidate.as_ref() != Some(&candidate) {
                    self.psn.catalog_candidate = Some(candidate);
                    return;
                }
                self.psn.catalog_pending = true;
                self.dispatch(
                    Command::Psn {
                        command: psn::Command::ImportCatalog { page },
                    },
                    "Importing rendered Plus packs…",
                );
            }
            return;
        }
        if !state.claim_run.active() {
            return;
        }
        let Some(mut value) = event.get("reading").cloned() else {
            return;
        };
        let label = value
            .as_object_mut()
            .and_then(|o| o.remove("account_label"))
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        value["account_hash"] = serde_json::json!(psn::claims::account_hash(&label));
        let Ok(reading) = serde_json::from_value::<psn::claims::Reading>(value) else {
            return;
        };
        if reading.signal == psn::claims::Signal::Loading {
            return;
        }
        let request_id = view.request.id.clone();
        let cookies = view.cookies().ok();
        let (tx, rx) = mpsc::channel();
        let demo = self.demo;
        std::thread::spawn(move || {
            let result = (|| {
                if let Some(cookies) = cookies {
                    ipc::blocking_request(
                        demo,
                        Command::Psn {
                            command: psn::Command::SaveBrowserSession {
                                request_id: request_id.clone(),
                                cookies,
                            },
                        },
                    )?;
                }
                ipc::blocking_request(
                    demo,
                    Command::Psn {
                        command: psn::Command::ClaimBatch {
                            command: psn::claims::Command::Inspect {
                                request_id,
                                reading,
                            },
                        },
                    },
                )
            })()
            .map_err(|e: anyhow::Error| safe_text(&e.to_string()));
            let _ = tx.send(result);
        });
        self.rx = Some(rx);
        self.busy = "Checking the reviewed PSN batch…".into();
    }
    pub fn psn_page(&mut self, ui: &mut egui::Ui) {
        let Some(state) = self.snapshot.as_ref().map(|s| s.psn.clone()) else {
            ui.spinner();
            return;
        };

        if !self.psn.settings_loaded {
            self.psn.policy = state.config.claim_preferences.clone();
            self.psn.region = state.config.region.clone();
            self.psn.notifications = state.config.notifications;
            self.psn.settings_loaded = true;
        }
        if let Some(request) = self.psn.request.clone() {
            if self.psn.catalog {
                if self.psn.catalog_seen.is_empty()
                    || self.psn.catalog_next
                    || self.psn.catalog_pending
                    || !state.sources.iter().any(|s| {
                        s.name == "Rendered PS Plus packs"
                            && s.last_success.is_some_and(|t| t >= request.requested_at)
                    })
                {
                    ui.label("Reading public Plus pack pages. Leave this panel open until the scan finishes.");
                } else {
                    ui.colored_label(ACCENT,format!("Scan complete. {} current packs. Close the catalog to select remaining packs.",state.catalog_ids.len()));
                }
                ui.label(format!(
                    "{} catalog pages read",
                    self.psn.catalog_seen.len()
                ));
                if ui.button("Close catalog").clicked() {
                    self.psn.view = None;
                    self.psn.request = None;
                    self.psn.catalog = false;
                }
                if self.psn.view.is_some() {
                    let rect = ui.available_rect_before_wrap();
                    self.psn.rect = Some(rect.shrink(4.));
                    ui.allocate_rect(rect, egui::Sense::hover());
                }
                return;
            }
            if request.offer_id.is_empty() {
                ui.heading("Connect PlayStation");
                ui.label("Checking your saved session. If Sony asks, sign in on its page. This panel closes when your profile appears.");
                if ui
                    .add_enabled(self.rx.is_none(), egui::Button::new("Cancel sign-in"))
                    .clicked()
                {
                    self.psn.view = None;
                    self.psn.request = None;
                    self.dispatch(
                        Command::Psn {
                            command: psn::Command::Close {
                                request_id: request.id,
                            },
                        },
                        "Closing sign-in…",
                    );
                }
                if !self.psn.browser_error.is_empty() {
                    ui.label(&self.psn.browser_error);
                }
                if self.psn.view.is_some() {
                    let rect = ui.available_rect_before_wrap();
                    self.psn.rect = Some(rect.shrink(4.));
                    ui.allocate_rect(rect, egui::Sense::hover());
                }
                return;
            }
            let title = state
                .offers
                .iter()
                .find(|o| o.id == request.offer_id)
                .map(|o| o.title.as_str())
                .unwrap_or("PlayStation offer");
            ui.add_space(8.);
            ui.label(RichText::new(title).strong());
            if state.claim_run.active() {
                ui.label("Approved free-claim batch: the app checks ownership and exact zero-cost offers. Sign-in, security checks and checkout errors pause the batch.");
                if ui
                    .add_enabled(self.rx.is_none(), egui::Button::new("Pause free claims"))
                    .clicked()
                {
                    self.dispatch(
                        Command::Psn {
                            command: psn::Command::ClaimBatch {
                                command: psn::claims::Command::Pause,
                            },
                        },
                        "Pausing PSN claims…",
                    );
                }
            } else {
                ui.label("You control this official page. Check the exact edition and final price before claiming.");
            }
            claim_progress(ui, &state.claim_run);
            if state.claim_run.can_resume()
                && ui
                    .add_enabled(
                        self.rx.is_none(),
                        egui::Button::new("Resume reviewed free-claim batch"),
                    )
                    .clicked()
            {
                self.dispatch(
                    Command::Psn {
                        command: psn::Command::ClaimBatch {
                            command: psn::claims::Command::Resume,
                        },
                    },
                    "Checking whether the reviewed PSN batch can resume…",
                );
            }
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(!self.demo, egui::Button::new("Open in normal browser"))
                    .clicked()
                {
                    ui.ctx()
                        .open_url(egui::OpenUrl::new_tab(request.url.clone()));
                    self.psn.view = None;
                }
                if ui.button("Save session and close").clicked() {
                    self.finish_psn(None);
                }
            });
            if !self.psn.browser_error.is_empty() {
                ui.colored_label(Color32::from_rgb(242, 193, 114), &self.psn.browser_error);
            }
            if !state.claim_run.active() {
                ui.label("After checking PlayStation’s result, record a user-confirmed outcome:");
                ui.horizontal_wrapped(|ui| {
                    for outcome in [
                        Confirmation::Claimed,
                        Confirmation::AlreadyOwned,
                        Confirmation::Skipped,
                        Confirmation::CouldNotClaim,
                    ] {
                        if ui
                            .add_enabled(self.rx.is_none(), egui::Button::new(outcome.label()))
                            .clicked()
                        {
                            self.finish_psn(Some(outcome));
                        }
                    }
                });
            }
            if self.psn.view.is_some() {
                let rect = ui.available_rect_before_wrap();
                self.psn.rect = Some(rect.shrink(4.));
                ui.allocate_rect(rect, egui::Sense::hover());
            }
            return;
        }
        if !state.config.region.is_empty() {
            ui.horizontal_wrapped(|ui| {
                self.psn_connection(ui);
                if ui
                    .add_enabled(self.rx.is_none(), egui::Button::new("Refresh Plus packs"))
                    .clicked()
                {
                    self.psn.catalog = true;
                    self.psn.catalog_seen.clear();
                    self.psn.catalog_candidate = None;
                    self.psn.catalog_failed = false;
                    self.psn.catalog_next = false;
                    self.psn.pending = Some((
                        OpenRequest {
                            id: "public-catalog".into(),
                            checklist_id: String::new(),
                            offer_id: String::new(),
                            url: psn::catalog::packs_url(&state.config.region, 1),
                            requested_at: humble_redeemer_core::model::now(),
                        },
                        vec![],
                    ));
                }
            });
        }
        egui::CollapsingHeader::new("Store settings and checklists").default_open(state.config.region.is_empty()).show(ui,|ui|{
          egui::ScrollArea::vertical().id_salt("store-options").max_height(230.).show(ui, |ui| {
        egui::CollapsingHeader::new("Store region and reminders").default_open(state.config.region.is_empty()).show(ui,|ui|{
            ui.label("Choose the locale matching your Sony account. This does not change the account’s region. Local history labels who observed each result.");
            ui.horizontal(|ui|{
                ui.add(egui::TextEdit::singleline(&mut self.psn.region).hint_text("Store locale, e.g. en-us").desired_width(180.));
                egui::ComboBox::from_id_salt("psn-region").selected_text("Examples").show_ui(ui,|ui|for locale in ["en-us","en-ca","en-gb","de-de","fr-fr","ja-jp","en-au"]{if ui.selectable_label(false,locale).clicked(){self.psn.region=locale.into();}});
            });
            ui.checkbox(&mut self.psn.notifications,"Notify me about known claim deadlines on this computer");
            if primary(ui,"Save PSN settings",self.rx.is_none()){self.dispatch(Command::Psn{command:psn::Command::Configure{region:self.psn.region.trim().to_lowercase(),notifications:self.psn.notifications}},"Saving PlayStation settings…");}
            if ui.button("Forget this region’s saved PSN browser session").clicked(){self.psn.clear_session();self.dispatch(Command::Psn{command:psn::Command::ForgetSession},"Forgetting only the PSN browser session…");}
        });
        egui::CollapsingHeader::new("Category preferences")
            .show(ui, |ui| self.psn_category_preferences(ui, &state));
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("Store: {}", state.config.region));
            if ui
                .add_enabled(
                    self.rx.is_none(),
                    egui::Button::new("Refresh public offers"),
                )
                .clicked()
            {
                self.dispatch(
                    Command::Psn {
                        command: psn::Command::Refresh,
                    },
                    "Reading official public PlayStation pages…",
                );
            }
        });
        egui::CollapsingHeader::new("Track an official offer link").show(ui,|ui|{
            ui.label("Use this when public discovery misses an offer. Price and eligibility remain Unknown until you check Sony’s page.");
            ui.add(egui::TextEdit::singleline(&mut self.psn.track_title).hint_text("Title"));
            ui.add(egui::TextEdit::singleline(&mut self.psn.track_url).hint_text("Official product or game URL for your store region"));
            egui::ComboBox::from_id_salt("psn-track-kind").selected_text(self.psn.track_category.unwrap_or(Category::Unknown).label()).show_ui(ui,|ui|for category in Category::ALL{ui.selectable_value(&mut self.psn.track_category,Some(category),category.label());});
            if ui.add_enabled(self.rx.is_none(),egui::Button::new("Track this link")).clicked(){self.dispatch(Command::Psn{command:psn::Command::Track{url:self.psn.track_url.clone(),title:self.psn.track_title.clone(),category:self.psn.track_category.unwrap_or(Category::Unknown)}},"Tracking a public PlayStation link…");}
        });
        if let Some(issue) = &state.notification_issue {
            ui.colored_label(Color32::from_rgb(242, 193, 114), issue);
        }
        if !state.claim_run.message.is_empty() && !state.claim_run.active() && !state.claim_run.paused {claim_progress(ui,&state.claim_run);}
        egui::CollapsingHeader::new("Saved checklists")
            .default_open(false)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("psn-lists")
                    .max_height(180.)
                    .show(ui, |ui| {
                        for list in state
                            .checklists
                            .iter()
                            .rev()
                            .filter(|l| l.region == state.config.region)
                        {
                            ui.label(format!(
                                "Checklist {} · {} offers",
                                &list.id[..8.min(list.id.len())],
                                list.offer_ids.len()
                            ));
                            for id in &list.offer_ids {
                                let Some(offer) = state.offers.iter().find(|o| &o.id == id) else {
                                    continue;
                                };
                                let record = state
                                    .history
                                    .iter()
                                    .rev()
                                    .find(|r| r.checklist_id == list.id && r.offer_id == *id);
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(&offer.title);
                                    if let Some(r) = record {
                                        ui.label(format!(
                                            "{} · {}",
                                            r.outcome.label(),
                                            r.recorded_by.label()
                                        ));
                                    }
                                    if ui
                                        .add_enabled(
                                            self.rx.is_none(),
                                            egui::Button::new(if record.is_some() {
                                                "Open again"
                                            } else {
                                                "Open official claim page"
                                            }),
                                        )
                                        .clicked()
                                    {
                                        self.dispatch(
                                            Command::Psn {
                                                command: psn::Command::Open {
                                                    checklist_id: list.id.clone(),
                                                    offer_id: id.clone(),
                                                },
                                            },
                                            "Opening an official page for you…",
                                        );
                                    }
                                });
                            }
                        }
                    });
            });
          });
        });
        if state.config.region.is_empty() {
            ui.label("Set your store locale to begin. No PSN sign-in is required to browse public offers.");
            return;
        }
        let packs = state.remaining_packs();
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    !packs.is_empty() && self.rx.is_none(),
                    egui::Button::new(if state.packs_current() {
                        format!("Select remaining Plus packs ({})", packs.len())
                    } else {
                        "Remaining Plus packs · refresh needed".into()
                    }),
                )
                .clicked()
            {
                self.psn.selected = packs;
                self.psn.review_claims = true;
            }
            if !self.psn.selected.is_empty() {
                if ui
                    .add_enabled(
                        self.rx.is_none() && !self.psn.selected.is_empty(),
                        egui::Button::new("Review free claims"),
                    )
                    .clicked()
                {
                    self.psn.review_claims = true;
                }
                if primary(
                    ui,
                    "Prepare selected checklist",
                    self.rx.is_none() && !self.psn.selected.is_empty(),
                ) {
                    let ids = self.psn.selected.iter().cloned().collect();
                    self.dispatch(
                        Command::Psn {
                            command: psn::Command::Plan { offer_ids: ids },
                        },
                        "Preparing a user-operated checklist…",
                    );
                    self.psn.selected.clear();
                }
            }
            if !self.psn.selected.is_empty() {
                ui.label(format!("{} selected", self.psn.selected.len()));
            }
            if !self.psn.selected.is_empty() && ui.button("Clear selection").clicked() {
                self.psn.selected.clear();
                self.psn.review_claims = false;
            }
        });
        if !state.packs_current() {
            ui.small("Use Refresh Plus packs to update the count. Cached offers may have changed.");
        }
        if !state.claim_run.message.is_empty()
            && (state.claim_run.active() || state.claim_run.paused)
        {
            claim_progress(ui, &state.claim_run);
            if state.claim_run.can_resume()
                && ui
                    .add_enabled(
                        self.rx.is_none(),
                        egui::Button::new("Resume reviewed free-claim batch"),
                    )
                    .clicked()
            {
                self.dispatch(
                    Command::Psn {
                        command: psn::Command::ClaimBatch {
                            command: psn::claims::Command::Resume,
                        },
                    },
                    "Checking whether the reviewed PSN batch can resume…",
                );
            }
        }
        if self.psn.review_claims && !self.psn.selected.is_empty() {
            ui.group(|ui|{
                ui.label(RichText::new(format!("{} offers · {}",self.psn.selected.len(),state.config.region)).strong());
                ui.label("Approve these items for this batch only. The app will claim only current $0 offers, skip paid/owned/unavailable items, and stop on an uncertain result. Sony may restrict automated account activity.");
                egui::ScrollArea::vertical().id_salt("psn-batch-review").max_height(150.).show(ui,|ui|for o in state.offers.iter().filter(|o|self.psn.selected.contains(&o.id)){ui.label(format!("{} · {} · {}",o.title,o.platforms.join(" / "),o.price.as_deref().unwrap_or("Price unknown")));});
                if ui.add_enabled(self.rx.is_none()&&!self.psn.selected.is_empty(),egui::Button::new("Approve and start free claims")).clicked(){
                    let offer_ids=self.psn.selected.iter().cloned().collect();self.psn.review_claims=false;
                    self.dispatch(Command::Psn{command:psn::Command::ClaimBatch{command:psn::claims::Command::Start{offer_ids}}},"Starting reviewed PSN batch…");
                }
                if ui.button("Back to selection").clicked(){self.psn.review_claims=false;}
            });
            return;
        }
        let gaps = state.sources.iter().filter(|s| s.issue.is_some()).count();
        if gaps > 0 {
            ui.colored_label(
                Color32::from_rgb(242, 193, 114),
                format!("{gaps} sources unavailable · Showing cached offers where available."),
            );
        }
        ui.add_space(6.);
        ui.separator();
        ui.add_space(4.);
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.psn.search)
                    .id(egui::Id::new("psn-search"))
                    .hint_text("Search PSN titles or history…")
                    .desired_width(200.)
                    .margin(egui::Margin::symmetric(9, 6)),
            );
            egui::ComboBox::from_id_salt("psn-category")
                .selected_text(
                    self.psn
                        .category
                        .map(Category::label)
                        .unwrap_or("All categories"),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.psn.category, None, "All categories");
                    for c in Category::ALL {
                        ui.selectable_value(&mut self.psn.category, Some(c), c.label());
                    }
                });
            egui::ComboBox::from_id_salt("psn-platform")
                .selected_text(if self.psn.platform.is_empty() {
                    "All platforms"
                } else {
                    &self.psn.platform
                })
                .show_ui(ui, |ui| {
                    for p in ["", "PS4", "PS5"] {
                        ui.selectable_value(
                            &mut self.psn.platform,
                            p.into(),
                            if p.is_empty() { "All platforms" } else { p },
                        );
                    }
                });
            ui.checkbox(&mut self.psn.unclaimed, "Hide recorded claims");
            ui.checkbox(&mut self.psn.expiring, "Ends within 72 hours");
        });
        egui::ScrollArea::vertical().show(ui,|ui|{
            let mut count=0;
            for o in state.offers.iter().filter(|o|o.region==state.config.region) {
                if !o.title.to_lowercase().contains(&self.psn.search.to_lowercase())||self.psn.category.is_some_and(|c|c!=o.category)||(!self.psn.platform.is_empty()&&!o.platforms.contains(&self.psn.platform))|| (self.psn.expiring&&!o.deadline.is_some_and(|t|t>now()&&t-now()<=72*3600))|| (self.psn.unclaimed&&state.history.iter().any(|r|r.offer_id==o.id&&matches!(r.outcome,Confirmation::Claimed|Confirmation::AlreadyOwned))){continue;}
                count+=1;ui.push_id(&o.id, |ui|card(ui,|ui|{
 ui.horizontal_wrapped(|ui|{
                    let mut selected=self.psn.selected.contains(&o.id);if ui.checkbox(&mut selected,design::title(&o.title,15.)).changed(){if selected{self.psn.selected.insert(o.id.clone());}else{self.psn.selected.remove(&o.id);}}
                    if let Some(record)=state.history.iter().rev().find(|r|r.offer_id==o.id){ui.label(format!("{} · {}",record.outcome.label(),record.recorded_by.label()));}
                    });ui.horizontal_wrapped(|ui|{ui.label(RichText::new(format!("{}    ·    {}    ·    {}",o.category.label(),o.price.as_deref().unwrap_or("Price unknown"),if o.platforms.is_empty(){"Platform unknown".to_string()}else{o.platforms.join(" / ")})).color(MUTED)); if ui.add_enabled(self.rx.is_none(),egui::Button::new("Open claim page")).clicked(){self.open_psn_offer(o.id.clone());}
                    });ui.collapsing("Requirements and details",|ui|{let mut excluded=self.psn.policy.excluded_offers.contains(&o.id);
                    if ui.add_enabled(self.rx.is_none(),egui::Checkbox::new(&mut excluded,"Exclude from matching offers")).changed(){
                        self.psn.policy.excluded_offers.retain(|id|id!=&o.id);
                        if excluded{self.psn.policy.excluded_offers.push(o.id.clone());}
                        self.save_psn_categories();
                    }
                    ui.label(format!("{} · {} · Edition: {}",o.category.label(),o.price.as_deref().unwrap_or("Price unknown — verify on PlayStation"),o.edition.as_deref().unwrap_or("Unknown")));
                    ui.label(format!("Platforms: {} · Subscription: {} · Base game needed: {}",if o.platforms.is_empty(){"Unknown".into()}else{o.platforms.join(", ")},known(o.subscription),known(o.base_game)));
                    ui.label(&o.entitlement);
                    ui.label(format!("Claim deadline: {} · Last public check: {}",o.deadline.map(stamp).unwrap_or_else(||"Unknown".into()),stamp(o.checked_at)));
                    ui.hyperlink_to("Official PlayStation page",&o.url);
                });}));ui.add_space(3.);
            }
            if count==0{ui.label("No matching offers. Check source coverage below, adjust filters, or refresh.");}
            egui::CollapsingHeader::new("Public sources and coverage").default_open(true).show(ui,|ui|{
                ui.label("Discovery may be incomplete. Public prices do not prove account eligibility or ownership. Missing fields stay Unknown.");
                for source in &state.sources {ui.hyperlink_to(&source.name,&source.url);ui.label(format!("{} offers · Last successful read: {}",source.count,source.last_success.map(stamp).unwrap_or_else(||"Unknown".into())));if let Some(issue)=&source.issue{ui.colored_label(Color32::from_rgb(242,193,114),issue);}}
            });
            egui::CollapsingHeader::new("Claim history").show(ui,|ui|for record in state.history.iter().rev().filter(|r|r.region==state.config.region&&r.title.to_lowercase().contains(&self.psn.search.to_lowercase())){
                ui.label(format!("{} · {} · {} · {}",record.title,record.outcome.label(),record.recorded_by.label(),stamp(record.at)));ui.small(&record.evidence);
            });
        });
    }
    pub fn connect_psn(&mut self) {
        self.page = Page::Psn;
        self.psn.account_ready = false;
        self.psn.profile_seen = None;
        if self
            .snapshot
            .as_ref()
            .is_some_and(|s| !s.psn.config.region.is_empty())
        {
            self.dispatch(
                Command::Psn {
                    command: psn::Command::ConnectAccount,
                },
                "Opening PlayStation sign-in…",
            );
        }
    }
    pub fn psn_connection(&mut self, ui: &mut egui::Ui) {
        if self.demo {
            return;
        }
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    self.rx.is_none() && self.psn.request.is_none(),
                    egui::Button::new(if self.psn.account_ready {
                        "Check connection"
                    } else {
                        "Connect PlayStation"
                    }),
                )
                .clicked()
            {
                self.connect_psn();
            }
            if self.psn.account_ready && self.rx.is_none() && self.error.is_empty() {
                ui.colored_label(design::GREEN, "Connected");
            }
        });
    }
    fn save_psn_categories(&mut self) {
        let policy = self.psn.policy.clone();
        // Preferences are ready; automatic Sony actions remain disabled pending approval review.
        self.dispatch(
            Command::Psn {
                command: psn::Command::SetClaimPreferences {
                    preferences: policy,
                },
            },
            "Saving PlayStation category preferences…",
        );
    }
    fn psn_category_preferences(&mut self, ui: &mut egui::Ui, state: &psn::State) {
        card(ui, |ui| {
            ui.heading("What do you want to collect?");
            ui.horizontal_wrapped(|ui| {
                if ui.button("Monthly games & giveaways").clicked() {
                    self.psn.policy.categories = vec![Category::Monthly, Category::Giveaway];
                }
                if ui.button("All free categories").clicked() {
                    self.psn.policy.categories = Category::ALL
                        .into_iter()
                        .filter(|c| *c != Category::Unknown)
                        .collect();
                }
            });
            ui.horizontal_wrapped(|ui| {
                for category in Category::ALL
                    .into_iter()
                    .filter(|c| *c != Category::Unknown)
                {
                    let mut included = self.psn.policy.categories.contains(&category);
                    if ui.checkbox(&mut included, category.label()).changed() {
                        self.psn.policy.categories.retain(|c| *c != category);
                        if included {
                            self.psn.policy.categories.push(category);
                        }
                    }
                }
            });
            ui.small("Free-to-play, demos and trials are excluded by default. PS Plus monthly games need an existing subscription. Demos and trials remain limited access.");
            ui.horizontal_wrapped(|ui| {
                if primary(ui, "Save category preferences", self.rx.is_none()) {
                    self.save_psn_categories();
                }
                if ui.button("Select matching unrecorded offers").clicked() {
                    self.psn.selected = state
                        .offers
                        .iter()
                        .filter(|o| self.psn.policy.matches(state, o))
                        .map(|o| o.id.clone())
                        .collect();
                }
            });
            ui.small("Preferences select matching offers. Review and approve a concrete free-claim batch to start; there is no standing automatic opt-in.");
        });
    }
    fn open_psn_offer(&mut self, offer_id: String) {
        if self.rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let demo = self.demo;
        std::thread::spawn(move || {
            let result = (|| -> anyhow::Result<Value> {
                let planned: Snapshot = serde_json::from_value(ipc::blocking_request(
                    demo,
                    Command::Psn {
                        command: psn::Command::Plan {
                            offer_ids: vec![offer_id.clone()],
                        },
                    },
                )?)?;
                let list = planned
                    .psn
                    .checklists
                    .last()
                    .ok_or_else(|| anyhow::anyhow!("Checklist not returned"))?;
                if list.offer_ids != vec![offer_id.clone()] {
                    anyhow::bail!("The checklist selection changed; open the offer again");
                }
                ipc::blocking_request(
                    demo,
                    Command::Psn {
                        command: psn::Command::Open {
                            checklist_id: list.id.clone(),
                            offer_id,
                        },
                    },
                )
            })()
            .map_err(|e| safe_text(&e.to_string()));
            let _ = tx.send(result);
        });
        self.rx = Some(rx);
        self.busy = "Opening the official claim page…".into();
    }
    fn finish_psn(&mut self, outcome: Option<Confirmation>) {
        if self.rx.is_some() {
            return;
        }
        let Some(request) = self.psn.request.clone() else {
            return;
        };
        let cookies = self.psn.view.as_ref().and_then(|v| v.cookies().ok());
        let (tx, rx) = mpsc::channel();
        let demo = self.demo;
        std::thread::spawn(move || {
            let result = (|| {
                if let Some(cookies) = cookies {
                    ipc::blocking_request(
                        demo,
                        Command::Psn {
                            command: psn::Command::SaveBrowserSession {
                                request_id: request.id.clone(),
                                cookies,
                            },
                        },
                    )?;
                }
                ipc::blocking_request(
                    demo,
                    Command::Psn {
                        command: if let Some(outcome) = outcome {
                            psn::Command::Confirm {
                                request_id: request.id,
                                outcome,
                            }
                        } else {
                            psn::Command::Close {
                                request_id: request.id,
                            }
                        },
                    },
                )
            })()
            .map_err(|e: anyhow::Error| safe_text(&e.to_string()));
            let _ = tx.send(result);
        });
        self.psn.park(
            self.snapshot
                .as_ref()
                .map(|s| s.psn.config.region.as_str())
                .unwrap_or_default(),
        );
        self.psn.request = None;
        self.rx = Some(rx);
        self.busy = "Saving your local PlayStation record…".into();
    }
}
fn known(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "Yes",
        Some(false) => "No",
        None => "Unknown",
    }
}
fn stamp(value: i64) -> String {
    humble_redeemer_core::psn::format_time(value)
}
