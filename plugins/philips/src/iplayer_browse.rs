//! iPlayer's home screen as a list: its programmes under the page's own
//! headings, read from Android's accessibility dump. Each card is a node
//! `<row's id>:<programme>:<row>:<column>` (the featured ones at the top:
//! `hero:<programme>:<column>:card`), which is also what the page's address
//! says is highlighted; a row's heading is `<row's id>_title`.
//! The dump can take a loaded TV most of a minute, so the list is kept
//! (`tveee_core::store`): shown at once, and read again in the background
//! when it's getting old.
//! Only read: choosing a programme presses nothing yet.

use crate::iplayer::attribute;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tveee_core::error::{Result, failed};
use tveee_core::more::Go;
use tveee_core::provider::{ContextList, ListItem};
use tveee_core::store;
use tveee_core::tv::Tv;

/// What the store keeps it as.
const SOURCE: &str = "iplayer";
/// Read again when older than this (seconds)...
const OLD: i64 = 600;
/// ...or than this when the highlighted card isn't in it.
const MISSING: i64 = 60;

/// The cards, and when they were read (seconds since 1970).
#[derive(Debug, Clone)]
struct Kept {
    at: i64,
    cards: Vec<Card>,
}

static KEPT: Mutex<Option<Kept>> = Mutex::new(None);
/// A read in the background is going, or one began this lately.
static READING: AtomicBool = AtomicBool::new(false);
static TRIED: Mutex<Option<Instant>> = Mutex::new(None);

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or_default())
}

/// The cards kept, from memory or else the store.
fn kept(tv: &Tv) -> Option<Kept> {
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    if kept.is_none() {
        *kept = load(tv).ok().flatten();
    }
    kept.clone()
}

fn load(tv: &Tv) -> Result<Option<Kept>> {
    let mut db = store::open()?;
    let Some(at) = store::fetched_at(&mut db, &tv.ip, SOURCE, "items")? else { return Ok(None) };
    let cards: Vec<Card> = store::load_items(&mut db, &tv.ip, SOURCE)?
        .into_iter()
        .filter_map(|i| {
            let (_, row, column) = card_id(&i.ident)?;
            Some(Card { id: i.ident, section: i.section, label: i.label, meta: i.meta, at: (row, column) })
        })
        .collect();
    Ok((!cards.is_empty()).then_some(Kept { at, cards }))
}

/// Keep `cards`, read just now.
pub fn keep(tv: &Tv, cards: &[Card]) {
    let items: Vec<store::Item> =
        cards.iter().map(|c| store::Item { ident: c.id.clone(), section: c.section.clone(), label: c.label.clone(), meta: c.meta.clone() }).collect();
    if let Err(e) = store::open().and_then(|mut db| store::save_items(&mut db, &tv.ip, SOURCE, &items)) {
        tveee_core::tlog!("iPlayer: programmes not saved: {e}");
    }
    *KEPT.lock().unwrap_or_else(PoisonError::into_inner) = Some(Kept { at: now(), cards: cards.to_vec() });
}

fn read(tv: &Tv) -> Result<Vec<Card>> {
    let found = cards(&crate::iplayer::dump_screen(tv)?);
    if found.is_empty() {
        return failed("couldn't read the programmes off the screen (the TV may be busy): open the list again to retry");
    }
    keep(tv, &found);
    Ok(found)
}

/// Whether a list read `age` seconds ago wants reading again.
fn stale(age: i64, highlighted_missing: bool) -> bool {
    age > OLD || (highlighted_missing && age > MISSING)
}

fn read_behind(tv: &Tv) {
    let mut tried = TRIED.lock().unwrap_or_else(PoisonError::into_inner);
    // one at a time, and a TV that couldn't isn't asked again at once
    if tried.is_some_and(|t| t.elapsed() < Duration::from_secs(120)) || READING.swap(true, Ordering::SeqCst) {
        return;
    }
    *tried = Some(Instant::now());
    let tv = Tv { ip: tv.ip.clone() };
    std::thread::spawn(move || {
        if let Err(e) = read(&tv) {
            tveee_core::tlog!("iPlayer: programmes not read again: {e}");
        }
        READING.store(false, Ordering::SeqCst);
    });
}

/// The list's key: another one each time it's been read, so that an open
/// list takes up the new one.
pub fn key(tv: &Tv) -> String {
    format!("{KEY}@{}", kept(tv).map_or(0, |k| k.at))
}

/// The home screen's list, `highlighted` being the page's: what's kept (read
/// again behind it if old), else read now.
pub fn list(tv: &Tv, highlighted: Option<&str>) -> Result<ContextList> {
    let Some(had) = kept(tv) else {
        let found = read(tv)?;
        let mut l = to_list(&found, highlighted);
        l.key = key(tv);
        return Ok(l);
    };
    let age = now() - had.at;
    if stale(age, highlighted.is_some_and(|h| !had.cards.iter().any(|c| c.id == h))) {
        read_behind(tv);
    }
    let mut l = to_list(&had.cards, highlighted);
    l.key = format!("{KEY}@{}", had.at);
    if age > OLD {
        l.title = format!("iPlayer (read {} ago)", ago(age));
    }
    Ok(l)
}

fn ago(seconds: i64) -> String {
    match seconds {
        s if s < 3600 => format!("{} min", s / 60),
        s if s < 86400 => format!("{} h", s / 3600),
        s => format!("{} days", s / 86400),
    }
}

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
    fn knows_when_to_read_again() {
        assert!(!stale(30, true) && !stale(300, false));
        assert!(stale(90, true) && stale(700, false));
        assert_eq!((ago(700), ago(7200), ago(200_000)), ("11 min".into(), "2 h".into(), "2 days".into()));
    }

    #[test]
    fn knows_the_home_screen() {
        assert!(home("https://x/tap/telly/iplayer?origin=portal#hero:a:0:card"));
        assert!(!home("https://x/tap/iplayer?origin=portal"));
        assert!(!home("https://x/tap/telly/iplayer/programme/a?origin=portal"));
    }
}
