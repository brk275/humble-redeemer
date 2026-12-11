//! Rendered public cards, deliberately separate from account ownership observations.
use super::*;
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Card {
    pub url: String,
    pub title: String,
    pub price: Option<String>,
    pub platforms: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub url: String,
    pub cards: Vec<Card>,
    pub page: usize,
    pub has_next: bool,
}
pub fn packs_url(region: &str, page: usize) -> String {
    format!(
        "https://store.playstation.com/{region}/category/50140526-145d-46be-9e23-c1fee7290df2/{page}/"
    )
}
impl State {
    pub(super) fn import_catalog(&mut self, store: &Store, page: Page) -> Result<()> {
        validate_region(&self.config.region)?;
        if !(1..=12).contains(&page.page)
            || page.url.trim_end_matches('/')
                != packs_url(&self.config.region, page.page).trim_end_matches('/')
            || page.cards.is_empty()
            || page.cards.len() > 100
        {
            bail!("Use a nonempty official Plus packs catalog page for the selected region");
        }
        // Validate the complete page before changing the inbox.
        let mut offers = HashMap::new();
        for card in page.cards {
            let mut url = validate_public_url(&card.url)?;
            if url.host_str() != Some("store.playstation.com")
                || !url
                    .path()
                    .starts_with(&format!("/{}/product/", self.config.region))
                || card.title.trim().is_empty()
                || card.title.len() > 200
                || card.price.as_ref().is_some_and(|s| s.len() > 80)
                || card.platforms.iter().any(|p| p != "PS4" && p != "PS5")
            {
                bail!("Invalid public catalog card; no offers were imported");
            }
            url.set_query(None);
            url.set_fragment(None);
            let id = offer_id(&self.config.region, url.as_str());
            offers.insert(id.clone(),Offer { id, region:self.config.region.clone(), title:safe_text(card.title.trim()),
                edition:None, category:Category::Pack, platforms:card.platforms,
                price:card.price.map(|p|safe_text(&p)),subscription:Some(true),base_game:None,
                entitlement:"PS Plus pack; base-game and delivery requirements must be checked on the exact product page".into(),
                deadline:None,url:url.into(), source:packs_url(&self.config.region,1),checked_at:now() });
        }
        let tx = store.db.unchecked_transaction()?;
        for offer in offers.values() {
            put_row(store, "psn_offers", &offer.id, offer)?;
        }
        tx.commit()?;
        for offer in offers.into_values() {
            self.offers.retain(|o| o.id != offer.id);
            self.offers.push(offer);
        }
        let root = packs_url(&self.config.region, 1);
        let count = self.offers.iter().filter(|o| o.source == root).count();
        self.sources.retain(|s| s.url != root);
        self.sources.push(Source {
            name: "Rendered PS Plus packs".into(),
            url: root,
            last_attempt: now(),
            last_success: (!page.has_next).then_some(now()),
            count,
            issue: page
                .has_next
                .then(|| "More catalog pages remain; coverage is incomplete".into()),
        });
        store.setting("psn-sources", &serde_json::to_string(&self.sources)?)?;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rendered_cards_preserve_prices_without_claiming_and_validate_atomically() {
        let d = tempfile::tempdir().unwrap();
        let store = Store::open(d.path().into(), true).unwrap();
        let mut s = State::load(&store, true).unwrap();
        let before = s.offers.len();
        let card = Card {
            url: "https://store.playstation.com/en-us/product/SYNTHETIC-PACK".into(),
            title: "Synthetic pack".into(),
            price: Some("$4.99".into()),
            platforms: vec!["PS5".into()],
        };
        let page = Page {
            url: packs_url("en-us", 1),
            cards: vec![card.clone()],
            page: 1,
            has_next: true,
        };
        s.import_catalog(&store, page.clone()).unwrap();
        assert_eq!(s.offers.len(), before + 1);
        assert!(s.history.is_empty());
        assert!(s.sources.last().unwrap().issue.is_some());
        s.import_catalog(&store, page.clone()).unwrap();
        assert_eq!(s.offers.len(), before + 1);
        let mut no_slash = page.clone();
        no_slash.url = no_slash.url.trim_end_matches('/').into();
        no_slash.has_next = false;
        s.import_catalog(&store, no_slash).unwrap();
        assert!(s.sources.last().unwrap().issue.is_none());
        assert!(s.sources.last().unwrap().last_success.is_some());
        let mut bad = page;
        bad.cards.push(Card {
            url: "https://example.com/en-us/product/OTHER".into(),
            ..card
        });
        assert!(s.import_catalog(&store, bad).is_err());
        assert_eq!(s.offers.len(), before + 1);
        assert_eq!(State::load(&store, true).unwrap().offers.len(), before + 1);
    }
}
