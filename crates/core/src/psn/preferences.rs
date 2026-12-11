//! Durable category preferences. Saving or matching preferences never claims a game.
use super::*;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Preferences {
    pub categories: Vec<Category>,
    pub excluded_offers: Vec<String>,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            categories: vec![
                Category::Monthly,
                Category::Giveaway,
                Category::Dlc,
                Category::Pack,
            ],
            excluded_offers: vec![],
        }
    }
}
impl Preferences {
    pub fn matches(&self, state: &State, offer: &Offer) -> bool {
        offer.region == state.config.region
            && offer.category != Category::Unknown
            && self.categories.contains(&offer.category)
            && !self.excluded_offers.contains(&offer.id)
            && !offer.deadline.is_some_and(|t| t <= now())
            && !state.history.iter().any(|r| {
                r.offer_id == offer.id
                    && matches!(
                        r.outcome,
                        Confirmation::Claimed | Confirmation::AlreadyOwned
                    )
            })
    }
    pub(super) fn validate(&self, state: &State) -> Result<()> {
        if self.categories.len() > 7
            || self.categories.contains(&Category::Unknown)
            || self.excluded_offers.len() > 5000
        {
            bail!("Choose known free-content categories and at most 5000 exclusions");
        }
        let mut seen = HashSet::new();
        if !self
            .categories
            .iter()
            .all(|c| seen.insert(format!("{c:?}")))
        {
            bail!("Choose each category only once");
        }
        let mut seen = HashSet::new();
        for id in &self.excluded_offers {
            if !seen.insert(id) || state.offer(id)?.region != state.config.region {
                bail!("Excluded offers must occur once and match this store region");
            }
        }
        Ok(())
    }
}
impl State {
    pub fn matches_claim_preferences(&self, offer: &Offer) -> bool {
        self.config.claim_preferences.matches(self, offer)
    }
    pub fn matching_offer_ids(&self) -> Vec<String> {
        self.offers
            .iter()
            .filter(|o| self.matches_claim_preferences(o))
            .map(|o| o.id.clone())
            .collect()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, Store, State) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().into(), true).unwrap();
        let state = State::load(&store, true).unwrap();
        (dir, store, state)
    }
    #[tokio::test]
    async fn preferences_persist_without_opening_or_claiming_and_f2p_is_opt_in() {
        let (_dir, mut store, mut state) = fixture();
        assert_eq!(state.matching_offer_ids().len(), 4);
        assert!(
            !state
                .config
                .claim_preferences
                .categories
                .contains(&Category::FreeToPlay)
        );
        let preferences = Preferences {
            categories: vec![Category::FreeToPlay, Category::Monthly],
            excluded_offers: vec!["psn-demo-0".into()],
        };
        state
            .handle(
                &mut store,
                Command::SetClaimPreferences {
                    preferences: preferences.clone(),
                },
                true,
            )
            .await
            .unwrap();
        assert_eq!(state.matching_offer_ids(), vec!["psn-demo-2"]);
        assert!(
            state.open_request.is_none() && state.checklists.is_empty() && state.history.is_empty()
        );
        assert_eq!(
            State::load(&store, true).unwrap().config.claim_preferences,
            preferences
        );
        let legacy: Config = serde_json::from_value(
            json!({"region":"en-us","notifications":false,"next_refresh":null}),
        )
        .unwrap();
        assert_eq!(legacy.claim_preferences, Preferences::default());
        assert!(
            serde_json::from_value::<Preferences>(json!({"categories":[],"enabled":true})).is_err()
        );
    }
    #[tokio::test]
    async fn matching_skips_expired_other_regions_and_recorded_results() {
        let (_dir, mut store, mut state) = fixture();
        state.offers[0].deadline = Some(now() - 1);
        state.offers[1].region = "en-gb".into();
        state.history.push(ClaimRecord {
            id: "synthetic".into(),
            checklist_id: "synthetic".into(),
            offer_id: "psn-demo-3".into(),
            region: "en-us".into(),
            title: "Synthetic".into(),
            outcome: Confirmation::AlreadyOwned,
            evidence: "Synthetic fixture".into(),
            recorded_by: RecordedBy::AssistantObserved,
            at: now(),
        });
        assert_eq!(state.matching_offer_ids(), vec!["psn-demo-4"]);
        let before = state.config.claim_preferences.clone();
        for preferences in [
            Preferences {
                categories: vec![Category::Unknown],
                excluded_offers: vec![],
            },
            Preferences {
                categories: vec![Category::Monthly, Category::Monthly],
                excluded_offers: vec![],
            },
            Preferences {
                categories: vec![],
                excluded_offers: vec!["psn-demo-1".into()],
            },
        ] {
            assert!(
                state
                    .handle(
                        &mut store,
                        Command::SetClaimPreferences { preferences },
                        true
                    )
                    .await
                    .is_err()
            );
            assert_eq!(state.config.claim_preferences, before);
        }
        let snapshot = serde_json::to_value(state.public()).unwrap();
        assert!(
            snapshot["config"]["claim_preferences"]
                .get("categories")
                .is_some()
        );
    }
}
