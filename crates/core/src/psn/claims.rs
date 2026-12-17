//! A fixed, explicitly started batch. No standing opt-in or unattended discovery.
use super::*;
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Run {
    pub checklist_id: String,
    pub items: Vec<Item>,
    pub paused: bool,
    pub message: String,
    pub account_hash: Option<String>,
    pub scope: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Item {
    pub offer_id: String,
    pub phase: Phase,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Pending,
    Opening,
    OfferSubmitted,
    CheckoutSubmitted,
    Uncertain,
    Claimed,
    Owned,
    Skipped,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Signal {
    Loading,
    ZeroLibrary,
    ZeroCart,
    Checkout,
    Owned,
    Paid,
    Unavailable,
    SignIn,
    Challenge,
    Agreement,
    Error,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reading {
    pub url: String,
    pub signal: Signal,
    pub account_hash: Option<String>,
    pub titles: Vec<String>,
    pub total: Option<String>,
}
pub fn account_hash(label: &str) -> Option<String> {
    (!label.trim().is_empty()).then(|| hex::encode(Sha256::digest(label.trim().as_bytes())))
}
pub fn bridge_nonce() -> String {
    uuid::Uuid::new_v4().to_string()
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Command {
    Start {
        offer_ids: Vec<String>,
    },
    Pause,
    Resume,
    Inspect {
        request_id: String,
        reading: Reading,
    },
}
impl Run {
    pub(super) fn load(store: &Store) -> Result<Self> {
        let mut run: Self = store
            .get_setting("psn-claim-run")?
            .map(|v| serde_json::from_str(&v))
            .transpose()?
            .unwrap_or_default();
        if run.items.iter().any(|i| {
            matches!(
                i.phase,
                Phase::Opening
                    | Phase::OfferSubmitted
                    | Phase::CheckoutSubmitted
                    | Phase::Uncertain
            )
        }) {
            for i in &mut run.items {
                if matches!(i.phase, Phase::OfferSubmitted | Phase::CheckoutSubmitted) {
                    i.phase = Phase::Uncertain;
                }
            }
            run.paused = true;
            run.message="Interrupted batch: inspect ownership before preparing a fresh retry. No claim is retried automatically.".into();
        }
        Ok(run)
    }
    fn save(&self, store: &Store) -> Result<()> {
        store.setting("psn-claim-run", &serde_json::to_string(self)?)
    }
    pub fn needs_reconciliation(&self) -> bool {
        self.items.iter().any(|i| {
            matches!(
                i.phase,
                Phase::OfferSubmitted | Phase::CheckoutSubmitted | Phase::Uncertain
            )
        })
    }
    pub fn can_resume(&self) -> bool {
        self.paused
            && !self.needs_reconciliation()
            && self
                .items
                .iter()
                .any(|i| matches!(i.phase, Phase::Opening | Phase::Pending))
    }
    pub fn active(&self) -> bool {
        !self.paused
            && self.items.iter().any(|i| {
                matches!(
                    i.phase,
                    Phase::Pending
                        | Phase::Opening
                        | Phase::OfferSubmitted
                        | Phase::CheckoutSubmitted
                        | Phase::Uncertain
                )
            })
    }
}
impl State {
    // History is local evidence, never a permit to click or to switch accounts.
    // Public snapshots from older workers can also be reconciled for display.
    pub fn reconcile_history(&mut self) -> bool {
        if !self.claim_run.paused {
            return false;
        }
        let Some(list) = self
            .checklists
            .iter()
            .find(|c| c.id == self.claim_run.checklist_id)
        else {
            return false;
        };
        if list.region != self.config.region
            || list
                .offer_ids
                .iter()
                .ne(self.claim_run.items.iter().map(|i| &i.offer_id))
            || self.claim_scope(&list.offer_ids).as_ref().ok() != Some(&self.claim_run.scope)
        {
            return false;
        }
        let mut changed = false;
        for item in &mut self.claim_run.items {
            if matches!(item.phase, Phase::Claimed | Phase::Owned | Phase::Skipped) {
                continue;
            }
            let Some(offer) = self
                .offers
                .iter()
                .find(|o| o.id == item.offer_id && o.region == list.region)
            else {
                continue;
            };
            let Some(record) = self.history.iter().rev().find(|r| {
                r.offer_id == item.offer_id
                    && r.region == list.region
                    && r.title == offer.title
                    && r.at >= list.created_at
            }) else {
                continue;
            };
            item.phase = match record.outcome {
                Confirmation::Claimed => Phase::Claimed,
                Confirmation::AlreadyOwned => Phase::Owned,
                _ => continue,
            };
            changed = true;
        }
        if changed && !self.claim_run.needs_reconciliation() {
            if self.claim_run.can_resume() {
                self.claim_run.message =
                    "Local history matched. Remaining items are paused.".into();
            } else {
                self.claim_run.paused = false;
                self.claim_run.message = "Batch complete. Matched local claim history. See history for the source of each result.".into();
            }
        }
        changed
    }
    pub(super) fn reconcile_and_save(&mut self, store: &Store) -> Result<()> {
        if self.reconcile_history() {
            self.claim_run.save(store)?;
        }
        Ok(())
    }
    pub(super) fn handle_claims(
        &mut self,
        store: &mut Store,
        command: Command,
    ) -> Result<Option<Value>> {
        match command {
            Command::Start { mut offer_ids } => {
                if self.open_request.is_some() || self.claim_run.active() {
                    bail!("Close or pause the current PSN work first");
                }
                offer_ids.sort();
                offer_ids.dedup();
                if offer_ids.is_empty() || offer_ids.len() > 500 {
                    bail!("Select between 1 and 500 offers");
                }
                for id in &offer_ids {
                    let o = self.offer(id)?;
                    if !self.matches_claim_preferences(o) {
                        bail!(
                            "Review current category preferences, region, expiry and ownership before starting"
                        );
                    }
                }
                let list = Checklist {
                    id: uuid::Uuid::new_v4().to_string(),
                    region: self.config.region.clone(),
                    offer_ids: offer_ids.clone(),
                    created_at: now(),
                };
                put_row(store, "psn_checklists", &list.id, &list)?;
                self.claim_run = Run {
                    scope: self.claim_scope(&offer_ids)?,
                    checklist_id: list.id.clone(),
                    items: offer_ids
                        .into_iter()
                        .map(|offer_id| Item {
                            offer_id,
                            phase: Phase::Pending,
                        })
                        .collect(),
                    message:
                        "Checking exact product pages; only current zero-cost claims are permitted"
                            .into(),
                    ..Run::default()
                };
                self.checklists.push(list);
                self.next_claim(store)?;
            }
            Command::Pause => {
                self.claim_run.paused = true;
                self.claim_run.message = if self.claim_run.needs_reconciliation() {
                    "Paused. Check the submitted item before retrying."
                } else {
                    "Batch paused."
                }
                .into();
                self.reconcile_history();
                self.claim_run.save(store)?;
            }
            Command::Resume => {
                if !self.claim_run.can_resume() {
                    bail!(
                        "Inspect the uncertain result and review a fresh retry batch; a submitted claim cannot resume blindly"
                    );
                }
                let ids = self
                    .claim_run
                    .items
                    .iter()
                    .map(|i| i.offer_id.clone())
                    .collect::<Vec<_>>();
                if self.claim_scope(&ids)? != self.claim_run.scope {
                    bail!("The reviewed PSN batch changed; review a fresh batch");
                }
                if let Some(request) = self.open_request.as_mut() {
                    if request.checklist_id != self.claim_run.checklist_id
                        || !self
                            .claim_run
                            .items
                            .iter()
                            .any(|i| i.offer_id == request.offer_id && i.phase == Phase::Opening)
                    {
                        bail!("Close the unrelated claim page before resuming");
                    }
                    request.requested_at = now();
                }
                self.claim_run.paused = false;
                self.claim_run.message = "Resuming the same reviewed batch".into();
                if self.open_request.is_none() {
                    for item in &mut self.claim_run.items {
                        if item.phase == Phase::Opening {
                            item.phase = Phase::Pending;
                        }
                    }
                    self.next_claim(store)?;
                }
                self.claim_run.save(store)?;
            }
            Command::Inspect {
                request_id,
                reading,
            } => {
                if !self.claim_run.active() {
                    return Ok(None);
                }
                let ids = self
                    .claim_run
                    .items
                    .iter()
                    .map(|i| i.offer_id.clone())
                    .collect::<Vec<_>>();
                if self.claim_scope(&ids)? != self.claim_run.scope {
                    self.pause_claim(
                        store,
                        "The reviewed PSN items or region changed; review a fresh batch",
                    )?;
                    return Ok(None);
                }
                let request = self
                    .open_request
                    .as_ref()
                    .filter(|r| r.id == request_id && now() - r.requested_at <= 1800)
                    .ok_or_else(|| anyhow!("Stale PSN claim window"))?
                    .clone();
                let index = self
                    .claim_run
                    .items
                    .iter()
                    .position(|i| i.offer_id == request.offer_id)
                    .ok_or_else(|| anyhow!("Offer is outside this approved batch"))?;
                let phase = self.claim_run.items[index].phase;
                let offer = self.offer(&request.offer_id)?.clone();
                let url = Url::parse(&reading.url)?;
                let checkout = url.host_str() == Some("checkout.playstation.com");
                if matches!(
                    reading.signal,
                    Signal::ZeroCart | Signal::ZeroLibrary | Signal::Owned
                ) && (checkout || reading.account_hash.is_none())
                    || (reading.signal == Signal::Checkout && !checkout)
                {
                    self.pause_claim(store,"Cannot verify this account or page. Check the signed-in profile and exact product before continuing.")?;
                    return Ok(None);
                }
                if checkout {
                    let product = offer.url.rsplit('/').next().unwrap_or("");
                    if !validate_navigation(&reading.url)
                        || url.scheme() != "https"
                        || url.host_str() != Some("checkout.playstation.com")
                        || url.path() != "/unified/cart"
                        || product.is_empty()
                        || url
                            .query_pairs()
                            .filter(|(k, _)| k.eq_ignore_ascii_case("sku"))
                            .count()
                            != 1
                        || !url.query_pairs().any(|(k, v)| {
                            k == "sku"
                                && v.strip_prefix(&format!("{product}-")).is_some_and(|tail| {
                                    !tail.is_empty()
                                        && tail.bytes().all(|b| b.is_ascii_alphanumeric())
                                })
                        })
                    {
                        bail!("Checkout does not match the exact reviewed product");
                    }
                } else if reading.url != offer.url {
                    if validate_navigation(&reading.url)
                        && matches!(
                            reading.signal,
                            Signal::SignIn | Signal::Challenge | Signal::Agreement | Signal::Error
                        )
                    {
                        self.pause_claim(store,"Sony requires attention on its official page; finish sign-in or inspect the error before continuing")?;
                    }
                    return Ok(None);
                }
                if reading.signal == Signal::Loading {
                    return Ok(None);
                }
                if let Some(account) = reading.account_hash.as_ref() {
                    if account.len() != 64 || !account.bytes().all(|b| b.is_ascii_hexdigit()) {
                        bail!("Invalid account observation");
                    }
                    if self
                        .claim_run
                        .account_hash
                        .as_ref()
                        .is_some_and(|a| a != account)
                    {
                        self.pause_claim(store, "The Sony account changed; review a fresh batch")?;
                        return Ok(None);
                    }
                    self.claim_run.account_hash = Some(account.clone());
                }
                let action = match reading.signal {
                    Signal::Owned => {
                        self.record_app_claim(
                            store,
                            &offer,
                            matches!(
                                phase,
                                Phase::OfferSubmitted | Phase::CheckoutSubmitted | Phase::Uncertain
                            ),
                        )?;
                        self.claim_run.items[index].phase = if phase == Phase::Opening {
                            Phase::Owned
                        } else {
                            Phase::Claimed
                        };
                        self.next_claim(store)?;
                        None
                    }
                    Signal::Paid | Signal::Unavailable if phase != Phase::Opening => {
                        self.pause_claim(store,"Offer changed after submission. Check your library before preparing another batch.")?;
                        return Ok(None);
                    }
                    Signal::Paid | Signal::Unavailable => {
                        self.claim_run.items[index].phase = Phase::Skipped;
                        self.next_claim(store)?;
                        None
                    }
                    Signal::ZeroLibrary | Signal::ZeroCart
                        if phase == Phase::Opening && self.claim_run.account_hash.is_some() =>
                    {
                        self.claim_run.items[index].phase = Phase::OfferSubmitted;
                        Some("offer")
                    }
                    Signal::Checkout
                        if phase == Phase::OfferSubmitted
                            && self.claim_run.account_hash.is_some()
                            && reading.titles == vec![offer.title.clone()]
                            && reading.total.as_deref() == Some("$0.00") =>
                    {
                        self.claim_run.items[index].phase = Phase::CheckoutSubmitted;
                        Some("checkout")
                    }
                    Signal::ZeroLibrary | Signal::ZeroCart if phase == Phase::OfferSubmitted => {
                        None
                    }
                    Signal::Checkout if phase == Phase::CheckoutSubmitted => None,
                    Signal::ZeroLibrary | Signal::ZeroCart | Signal::Checkout => {
                        self.pause_claim(store,"Claim needs review: account, cart contents, total or prior submission could not be verified")?;
                        None
                    }
                    Signal::SignIn | Signal::Challenge | Signal::Agreement | Signal::Error => {
                        self.pause_claim(store,"Sony requires attention or returned an error. No automatic retry was submitted.")?;
                        None
                    }
                    Signal::Loading => None,
                };
                // The intent reaches durable storage BEFORE a native click is permitted.
                self.claim_run.save(store)?;
                if let Some(action) = action {
                    return Ok(Some(
                        json!({"psn_claim_permit":action,"request_id":request_id}),
                    ));
                }
            }
        }
        Ok(None)
    }
    fn pause_claim(&mut self, store: &Store, message: &str) -> Result<()> {
        self.claim_run.paused = true;
        self.claim_run.message = message.into();
        self.claim_run.save(store)
    }
    fn claim_scope(&self, ids: &[String]) -> Result<String> {
        let offers = ids
            .iter()
            .map(|id| {
                self.offer(id)
                    .map(|o| (&o.id, &o.title, &o.url, o.category, &o.region))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(hex::encode(Sha256::digest(serde_json::to_vec(&(
            &self.config.region,
            offers,
        ))?)))
    }
    fn next_claim(&mut self, store: &Store) -> Result<()> {
        if let Some(item) = self
            .claim_run
            .items
            .iter_mut()
            .find(|i| i.phase == Phase::Pending)
        {
            item.phase = Phase::Opening;
            let id = item.offer_id.clone();
            let offer = self.offer(&id)?;
            self.open_request = Some(OpenRequest {
                id: uuid::Uuid::new_v4().to_string(),
                checklist_id: self.claim_run.checklist_id.clone(),
                offer_id: id,
                url: offer.url.clone(),
                requested_at: now(),
            });
        } else {
            self.open_request = None;
            self.claim_run.message =
                "Batch finished. Review app-observed outcomes and skipped items.".into();
        }
        self.claim_run.save(store)
    }
    fn record_app_claim(&mut self, store: &Store, offer: &Offer, submitted: bool) -> Result<()> {
        let record=ClaimRecord{id:format!("app:{}:{}",self.claim_run.checklist_id,offer.id),checklist_id:self.claim_run.checklist_id.clone(),offer_id:offer.id.clone(),region:offer.region.clone(),title:offer.title.clone(),outcome:if submitted{Confirmation::Claimed}else{Confirmation::AlreadyOwned},evidence:"App-observed Owned on the exact official product page; separate from independently verified ownership.".into(),recorded_by:RecordedBy::AppObserved,at:now()};
        put_row(store, "psn_history", &record.id, &record)?;
        self.history.retain(|r| r.id != record.id);
        self.history.push(record);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resuming_preserves_scope_and_never_replays_a_submission() {
        let (_d, mut store, mut s) = setup();
        s.handle_claims(
            &mut store,
            Command::Start {
                offer_ids: vec!["psn-demo-0".into()],
            },
        )
        .unwrap();
        s.handle_claims(&mut store, Command::Pause).unwrap();
        s.handle_claims(&mut store, Command::Resume).unwrap();
        assert!(s.claim_run.active());
        let r = reading(&s, Signal::ZeroCart);
        inspect(&mut s, &mut store, r).unwrap();
        s.handle_claims(&mut store, Command::Pause).unwrap();
        assert!(s.handle_claims(&mut store, Command::Resume).is_err());
        let (_d, mut store, mut s) = setup();
        s.handle_claims(
            &mut store,
            Command::Start {
                offer_ids: vec!["psn-demo-0".into()],
            },
        )
        .unwrap();
        s.offers[0].title = "Changed edition".into();
        let r = reading(&s, Signal::ZeroCart);
        assert!(inspect(&mut s, &mut store, r).unwrap().is_none());
        assert!(s.claim_run.paused);
        assert!(s.history.is_empty());
    }
    #[tokio::test]
    async fn separate_checklist_receipt_resolves_paused_submission_without_replay() {
        let (_d, mut store, mut s) = setup();
        let id = "psn-demo-0".to_string();
        s.handle_claims(
            &mut store,
            Command::Start {
                offer_ids: vec![id.clone()],
            },
        )
        .unwrap();
        let reading = reading(&s, Signal::ZeroCart);
        inspect(&mut s, &mut store, reading).unwrap();
        s.handle_claims(&mut store, Command::Pause).unwrap();
        s.open_request = None;
        let mut list = s.checklists.last().unwrap().clone();
        list.id = "separate".into();
        s.checklists.push(list.clone());
        s.handle(
            &mut store,
            super::super::Command::RecordObservations {
                checklist_id: list.id,
                observations: vec![Observation {
                    offer_id: id,
                    outcome: ObservedOutcome::Claimed,
                }],
            },
            true,
        )
        .await
        .unwrap();
        assert_eq!(s.claim_run.items[0].phase, Phase::Claimed);
        assert!(!s.claim_run.paused && !s.claim_run.active());
        assert!(s.open_request.is_none());
        assert_eq!(Run::load(&store).unwrap().items[0].phase, Phase::Claimed);
        assert!(s.handle_claims(&mut store, Command::Resume).is_err());
        assert_eq!(s.history.len(), 1);
        assert_eq!(s.history[0].recorded_by, RecordedBy::AssistantObserved);
        assert!(matches!(
            serde_json::from_str::<ObservedOutcome>(r#""already_owned""#).unwrap(),
            ObservedOutcome::AlreadyInLibrary
        ));
    }

    #[test]
    fn recovery_requires_matching_success_and_keeps_remaining_work_paused() {
        let (_d, mut store, mut s) = setup();
        s.save_config(&store).unwrap();
        s.handle_claims(
            &mut store,
            Command::Start {
                offer_ids: vec!["psn-demo-0".into(), "psn-demo-1".into()],
            },
        )
        .unwrap();
        let r = reading(&s, Signal::ZeroCart);
        inspect(&mut s, &mut store, r).unwrap();
        let offer = s.offers[0].clone();
        s.record_app_claim(&store, &offer, false).unwrap();
        assert!(!s.reconcile_history());
        let mut recovered = State::load(&store, true).unwrap();
        assert_eq!(recovered.claim_run.items[0].phase, Phase::Owned);
        assert!(recovered.claim_run.can_resume() && !recovered.claim_run.active());
        assert!(recovered.open_request.is_none());
        assert!(!recovered.reconcile_history());
        s.claim_run.paused = true;
        for i in 0..6 {
            let mut copy = s.clone();
            let r = &mut copy.history[0];
            match i {
                0 => r.region = "fr-fr".into(),
                1 => r.title.push_str(" deluxe"),
                2 => r.at = 0,
                3 => r.outcome = Confirmation::CouldNotClaim,
                4 => r.offer_id = "unrelated".into(),
                _ => copy.claim_run.scope.clear(),
            }
            assert!(!copy.reconcile_history());
            assert!(copy.claim_run.needs_reconciliation());
        }
    }
    fn setup() -> (tempfile::TempDir, Store, State) {
        let d = tempfile::tempdir().unwrap();
        let store = Store::open(d.path().into(), true).unwrap();
        let state = State::load(&store, true).unwrap();
        (d, store, state)
    }
    fn reading(s: &State, signal: Signal) -> Reading {
        Reading {
            url: s.open_request.as_ref().unwrap().url.clone(),
            signal,
            account_hash: account_hash("synthetic-account"),
            titles: vec![],
            total: None,
        }
    }
    fn inspect(s: &mut State, store: &mut Store, r: Reading) -> Result<Option<Value>> {
        let id = s.open_request.as_ref().unwrap().id.clone();
        s.handle_claims(
            store,
            Command::Inspect {
                request_id: id,
                reading: r,
            },
        )
    }
    #[test]
    fn only_exact_checkout_and_current_profile_can_advance() {
        for signal in [
            Signal::Owned,
            Signal::Checkout,
            Signal::Paid,
            Signal::Unavailable,
        ] {
            let (_d, mut store, mut s) = setup();
            s.handle_claims(
                &mut store,
                Command::Start {
                    offer_ids: vec!["psn-demo-0".into()],
                },
            )
            .unwrap();
            let r = reading(&s, Signal::ZeroCart);
            inspect(&mut s, &mut store, r).unwrap();
            let mut r = reading(&s, signal);
            r.account_hash = None;
            r.titles = vec![s.offers[0].title.clone()];
            r.total = Some("$0.00".into());
            assert!(inspect(&mut s, &mut store, r).unwrap().is_none());
            assert!(s.claim_run.paused && !s.claim_run.can_resume());
            assert!(s.history.is_empty());
        }
    }
    #[test]
    fn batch_is_frozen_and_opening_never_claims() {
        let (_d, mut store, mut s) = setup();
        assert!(
            s.handle_claims(
                &mut store,
                Command::Start {
                    offer_ids: vec!["psn-demo-2".into()]
                }
            )
            .is_err()
        );
        s.handle_claims(
            &mut store,
            Command::Start {
                offer_ids: vec!["psn-demo-0".into(), "psn-demo-1".into()],
            },
        )
        .unwrap();
        assert!(s.history.is_empty());
        assert_eq!(s.claim_run.items.len(), 2);
        let r = reading(&s, Signal::Owned);
        inspect(&mut s, &mut store, r).unwrap();
        assert_eq!(s.history[0].outcome, Confirmation::AlreadyOwned);
        assert_eq!(s.history[0].recorded_by, RecordedBy::AppObserved);
        let r = reading(&s, Signal::Paid);
        inspect(&mut s, &mut store, r).unwrap();
        assert!(!s.claim_run.active());
        assert_eq!(s.history.len(), 1);
    }
    #[test]
    fn zero_checkout_requires_exact_item_total_and_saved_intent() {
        let (_d, mut store, mut s) = setup();
        s.handle_claims(
            &mut store,
            Command::Start {
                offer_ids: vec!["psn-demo-0".into()],
            },
        )
        .unwrap();
        let r = reading(&s, Signal::ZeroCart);
        assert_eq!(
            inspect(&mut s, &mut store, r.clone()).unwrap().unwrap()["psn_claim_permit"],
            "offer"
        );
        assert!(inspect(&mut s, &mut store, r).unwrap().is_none());
        let saved: Run =
            serde_json::from_str(&store.get_setting("psn-claim-run").unwrap().unwrap()).unwrap();
        assert_eq!(saved.items[0].phase, Phase::OfferSubmitted);
        let mut r = reading(&s, Signal::Checkout);
        r.url = "https://checkout.playstation.com/unified/cart?sku=SYNTHETIC-DEMO-0-U001".into();
        r.titles = vec![s.offers[0].title.clone()];
        r.total = Some("$0.00".into());
        assert_eq!(
            inspect(&mut s, &mut store, r.clone()).unwrap().unwrap()["psn_claim_permit"],
            "checkout"
        );
        assert!(inspect(&mut s, &mut store, r).unwrap().is_none());
        assert!(s.history.is_empty());
        let restored = State::load(&store, true).unwrap();
        assert!(restored.claim_run.paused);
        assert_eq!(restored.claim_run.items[0].phase, Phase::Uncertain);
        assert!(s.public().claim_run.account_hash.is_none());
        let r = reading(&s, Signal::Owned);
        inspect(&mut s, &mut store, r).unwrap();
        assert_eq!(s.history[0].outcome, Confirmation::Claimed);
    }
    #[test]
    fn paid_mixed_stale_and_changed_account_never_receive_purchase_permits() {
        for (titles, total) in [
            (vec!["wrong edition".into()], "$0.00"),
            (vec![], "$0.00"),
            (
                vec![
                    "Synthetic PlayStation PS Plus monthly".into(),
                    "extra item".into(),
                ],
                "$0.00",
            ),
            (
                vec!["Synthetic PlayStation PS Plus monthly".into()],
                "$0.01",
            ),
        ] {
            let (_d, mut store, mut s) = setup();
            s.handle_claims(
                &mut store,
                Command::Start {
                    offer_ids: vec!["psn-demo-0".into()],
                },
            )
            .unwrap();
            let r = reading(&s, Signal::ZeroCart);
            inspect(&mut s, &mut store, r).unwrap();
            let mut r = reading(&s, Signal::Checkout);
            r.url =
                "https://checkout.playstation.com/unified/cart?sku=SYNTHETIC-DEMO-0-U001".into();
            r.titles = titles;
            r.total = Some(total.into());
            assert!(inspect(&mut s, &mut store, r).unwrap().is_none());
            assert!(s.claim_run.paused);
            assert!(s.history.is_empty());
        }
        let (_d, mut store, mut s) = setup();
        s.handle_claims(
            &mut store,
            Command::Start {
                offer_ids: vec!["psn-demo-0".into()],
            },
        )
        .unwrap();
        let mut r = reading(&s, Signal::ZeroCart);
        r.account_hash = None;
        assert!(inspect(&mut s, &mut store, r).unwrap().is_none());
        assert!(s.claim_run.paused);
        let (_d, mut store, mut s) = setup();
        s.handle_claims(
            &mut store,
            Command::Start {
                offer_ids: vec!["psn-demo-0".into()],
            },
        )
        .unwrap();
        let r = reading(&s, Signal::ZeroCart);
        inspect(&mut s, &mut store, r).unwrap();
        let mut r = reading(&s, Signal::ZeroCart);
        r.account_hash = account_hash("different-synthetic-account");
        assert!(inspect(&mut s, &mut store, r).unwrap().is_none());
        assert!(s.claim_run.paused);
    }
}
