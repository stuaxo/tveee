//! iPlayer's home screen as a list: its programmes under the page's own
//! headings, read from Android's accessibility dump. Each card is a node
//! `<row's id>:<programme>:<row>:<column>` (the featured ones at the top:
//! `hero:<programme>:<column>:card`), which is also what the page's address
//! says is highlighted; a row's heading is `<row's id>_title`.
//! Only read: choosing a programme presses nothing yet.

use crate::iplayer::attribute;
use tveee_core::more::Go;
use tveee_core::provider::{ContextList, ListItem};

/// An item's link: this, then the card's id.
pub const LINK: &str = "iplayer-card:";
/// The list's key, and what it lists.
pub const KEY: &str = "iplayer-programmes";
/// What the list lists ([`ContextList::kind`]).
pub const KIND: &str = "programmes";

/// A programme's card on the screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    /// The page's id for it: "editorial:m00351xg:1:0".
    pub id: String,
    /// Its row's heading: "New & Trending".
    pub section: String,
    /// What the card says (title, and for most the blurb, all in one).
    pub label: String,
    /// How long it is or has left, when the card starts with that.
    pub meta: Option<String>,
    /// Row (0: the featured ones) and column.
    pub at: (u32, u32),
}

/// Whether `url` is iPlayer's home screen.
pub fn home(url: &str) -> bool {
    url.split(['?', '#']).next().is_some_and(|p| p.ends_with("/tap/telly/iplayer"))
}

/// A card id's row id, row and column.
fn card_id(id: &str) -> Option<(&str, u32, u32)> {
    let parts: Vec<&str> = id.split(':').collect();
    match parts.as_slice() {
        ["hero", _, column, "card"] => Some(("hero", 0, column.parse().ok()?)),
        [row_id, _, row, column] => Some((row_id, row.parse().ok()?, column.parse().ok()?)),
        _ => None,
    }
}

/// "52 mins left The Traitors" -> ("The Traitors", "52 mins left").
fn split_length(text: &str) -> (&str, Option<&str>) {
    if let Some(rest) = text.strip_prefix("Next episode ") {
        return (rest, Some("next episode"));
    }
    let digits = text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits > 0 {
        for unit in [" mins left ", " mins "] {
            if let Some(rest) = text[digits..].strip_prefix(unit) {
                return (rest, Some(text[..digits + unit.len()].trim_end()));
            }
        }
    }
    (text, None)
}

/// The cards in a `uiautomator dump` of the home screen, row by row.
pub fn cards(dump: &str) -> Vec<Card> {
    let nodes: Vec<(String, String)> =
        dump.split("<node").filter_map(|n| Some((attribute(n, "resource-id")?, attribute(n, "content-desc").unwrap_or_default()))).collect();
    let heading = |row_id: &str| {
        let title = format!("{row_id}_title");
        match nodes.iter().find(|(id, d)| *id == title && !d.is_empty()) {
            Some((_, d)) => d.trim_end_matches('.').to_string(),
            None if row_id == "hero" => "Featured".into(),
            None => row_id.to_string(),
        }
    };
    let mut found: Vec<Card> = nodes
        .iter()
        .filter_map(|(id, text)| {
            let (row_id, row, column) = card_id(id)?;
            // the featured ones say "Title. Blurb. ...": the title will do
            let text = if row_id == "hero" { text.split(". ").next().unwrap_or(text) } else { text };
            let (label, meta) = split_length(text.trim());
            (!label.is_empty()).then(|| Card {
                id: id.clone(),
                section: heading(row_id),
                label: label.into(),
                meta: meta.map(str::to_string),
                at: (row, column),
            })
        })
        .collect();
    found.sort_by_key(|c| c.at);
    found.dedup_by(|a, b| a.id == b.id);
    found
}

/// The cards as a list, `highlighted` being the page's.
pub fn to_list(found: &[Card], highlighted: Option<&str>) -> ContextList {
    ContextList {
        title: "iPlayer".into(),
        kind: KIND,
        key: KEY.into(),
        at: found.iter().position(|c| Some(c.id.as_str()) == highlighted),
        items: found
            .iter()
            .map(|c| ListItem {
                id: c.id.clone(),
                label: c.label.clone(),
                meta: c.meta.clone(),
                folder: false,
                section: Some(c.section.clone()),
                go: Go::Link(format!("{LINK}{}", c.id)),
            })
            .collect(),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUMP: &str = r#"<node resource-id="primary-nav:home" content-desc="Home " />
<node resource-id="watching_title" content-desc="Continue watching..." />
<node resource-id="watching:m0022lxh:3:0" content-desc="52 mins left The Traitors NZ Series 1: Episode 1" />
<node resource-id="editorial_title" content-desc="New &amp; Trending" />
<node resource-id="editorial:m00351xg:1:0" content-desc="59 mins News Question Time" />
<node resource-id="editorial:b00mx9xb:1:1" content-desc="Food MasterChef" />
<node resource-id="hero:m002zl60:0:add" content-desc="Add to Watchlist" />
<node resource-id="hero:p08gpftk:1:card" content-desc="Mandy. Mandy rarely dabbles. Comedy." />
<node resource-id="hero:m002zl60:0:card" content-desc="Blue Planet III. Venture deeper." />
<node resource-id="watching:m00328sr:3:1" content-desc="Next episode Only Connect" />"#;

    #[test]
    fn lists_the_cards_under_their_headings_in_page_order() {
        let found = cards(DUMP);
        let seen: Vec<(&str, &str, Option<&str>)> = found.iter().map(|c| (c.section.as_str(), c.label.as_str(), c.meta.as_deref())).collect();
        assert_eq!(
            seen,
            [
                ("Featured", "Blue Planet III", None),
                ("Featured", "Mandy", None),
                ("New & Trending", "News Question Time", Some("59 mins")),
                ("New & Trending", "Food MasterChef", None),
                ("Continue watching", "The Traitors NZ Series 1: Episode 1", Some("52 mins left")),
                ("Continue watching", "Only Connect", Some("next episode")),
            ]
        );
        assert_eq!(to_list(&found, Some("editorial:b00mx9xb:1:1")).at, Some(3));
    }

    #[test]
    fn knows_the_home_screen() {
        assert!(home("https://x/tap/telly/iplayer?origin=portal#hero:a:0:card"));
        assert!(!home("https://x/tap/iplayer?origin=portal"));
        assert!(!home("https://x/tap/telly/iplayer/programme/a?origin=portal"));
    }
}
