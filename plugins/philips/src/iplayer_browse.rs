//! iPlayer's home screen and programme pages as lists, read from Android's
//! accessibility dump. On the home screen each card is a node
//! `<row's id>:<programme>:<row>:<column>` (the featured ones at the top:
//! `hero:<programme>:<column>:card`), which is also what the page's address
//! says is highlighted; a row's heading is `<row's id>_title`. A
//! programme's page has its play button (`cta:<episode>`) and, in a
//! `programme-grid`, a node an episode, named by its id.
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

/// A page of iPlayer's that lists programmes.
#[derive(Debug, Clone, PartialEq)]
pub enum Page {
    /// The home screen.
    Home,
    /// A programme's.
    Programme {
        /// The programme's id.
        id: String,
        /// Which of its tabs (a series), if the address says.
        tab: Option<String>,
    },
}

impl Page {
    /// The page at `url`, if it's one of these.
    pub fn of(url: &str) -> Option<Page> {
        let path = url.split(['?', '#']).next()?;
        let rest = path.split_once("/tap/telly/iplayer")?.1;
        if rest.is_empty() {
            return Some(Page::Home);
        }
        let mut parts = rest.strip_prefix("/programme/")?.split('/');
        let id = parts.next().filter(|i| !i.is_empty())?.to_string();
        Some(Page::Programme { id, tab: parts.next().map(str::to_string) })
    }

    /// What the store keeps its list as.
    fn source(&self) -> String {
        match self {
            Page::Home => "iplayer".into(),
            Page::Programme { id, tab } => format!("iplayer-programme:{id}/{}", tab.as_deref().unwrap_or_default()),
        }
    }

    /// Its cards in a dump of it.
    pub fn cards(&self, dump: &str) -> Vec<Card> {
        match self {
            Page::Home => cards(dump),
            Page::Programme { id, tab } => episodes(dump, id, tab.as_deref()),
        }
    }
}

/// Whether `id` looks like one of the BBC's programme ids ("m002zl67").
fn programme_id(id: &str) -> bool {
    let b = id.as_bytes();
    b.len() >= 8 && b[0].is_ascii_lowercase() && b[1].is_ascii_digit() && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// The cards in a dump of programme `id`'s page: what its button plays,
/// then the episodes of the tab shown. None if the dump isn't of that page.
pub fn episodes(dump: &str, id: &str, tab: Option<&str>) -> Vec<Card> {
    let nodes = nodes(dump);
    let said = |wanted: &str| nodes.iter().find(|(i, d)| i == wanted && !d.is_empty()).map(|(_, d)| d.clone());
    let Some(title) = said(&format!("{id}-title")) else { return Vec::new() };
    let heading = tab.and_then(said).unwrap_or_else(|| "Episodes".into());
    let play = nodes.iter().find(|(i, d)| i.starts_with("cta:") && !d.is_empty()).map(|(i, d)| {
        // "<title> <episode> · 58 mins Start watching"
        let d = d.strip_prefix(title.as_str()).unwrap_or(d).trim();
        Card { id: i.clone(), section: title.clone(), label: d.into(), meta: None, at: (0, 0) }
    });
    let grid = nodes.iter().skip_while(|(i, _)| i != "programme-grid").filter(|(i, d)| programme_id(i) && !d.is_empty()).map(|(i, d)| {
        let (label, meta) = split_length(d.trim());
        Card { id: i.clone(), section: heading.clone(), label: label.into(), meta: meta.map(str::to_string), at: (1, 0) }
    });
    let mut found: Vec<Card> = play.into_iter().chain(grid).collect();
    found.iter_mut().zip(0..).for_each(|(c, n)| c.at.1 = n);
    found
}

/// Each node's id and what it says.
fn nodes(dump: &str) -> Vec<(String, String)> {
    dump.split("<node").filter_map(|n| Some((attribute(n, "resource-id")?, attribute(n, "content-desc").unwrap_or_default()))).collect()
}
/// Read again when older than this (seconds)...
const OLD: i64 = 600;
/// ...or than this when the highlighted card isn't in it.
const MISSING: i64 = 60;

/// A page's cards, and when they were read (seconds since 1970).
#[derive(Debug, Clone)]
struct Kept {
    source: String,
    at: i64,
    cards: Vec<Card>,
}

/// The page last looked at.
static KEPT: Mutex<Option<Kept>> = Mutex::new(None);
/// A read in the background is going.
static READING: AtomicBool = AtomicBool::new(false);
/// The page last read in the background, and when.
static TRIED: Mutex<Option<(String, Instant)>> = Mutex::new(None);

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or_default())
}

/// `page`'s cards as kept, from memory or else the store.
fn kept(tv: &Tv, page: &Page) -> Option<Kept> {
    let source = page.source();
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    if kept.as_ref().is_none_or(|k| k.source != source) {
        *kept = load(tv, &source).ok().flatten();
    }
    kept.clone().filter(|k| k.source == source)
}

fn load(tv: &Tv, source: &str) -> Result<Option<Kept>> {
    let mut db = store::open()?;
    let Some(at) = store::fetched_at(&mut db, &tv.ip, source, "items")? else { return Ok(None) };
    let cards: Vec<Card> = store::load_items(&mut db, &tv.ip, source)?
        .into_iter()
        .zip(0..)
        .map(|(i, n)| Card { id: i.ident, section: i.section, label: i.label, meta: i.meta, at: (0, n) })
        .collect();
    Ok((!cards.is_empty()).then_some(Kept { source: source.into(), at, cards }))
}

/// Keep `page`'s `cards`, read just now.
pub fn keep(tv: &Tv, page: &Page, cards: &[Card]) {
    let source = page.source();
    let items: Vec<store::Item> =
        cards.iter().map(|c| store::Item { ident: c.id.clone(), section: c.section.clone(), label: c.label.clone(), meta: c.meta.clone() }).collect();
    if let Err(e) = store::open().and_then(|mut db| store::save_items(&mut db, &tv.ip, &source, &items)) {
        tveee_core::tlog!("iPlayer: list not saved: {e}");
    }
    *KEPT.lock().unwrap_or_else(PoisonError::into_inner) = Some(Kept { source, at: now(), cards: cards.to_vec() });
}

fn read(tv: &Tv, page: &Page) -> Result<Vec<Card>> {
    let found = page.cards(&crate::iplayer::dump_screen(tv)?);
    if found.is_empty() {
        return failed("couldn't read the programmes off the screen (the TV may be busy): open the list again to retry");
    }
    keep(tv, page, &found);
    Ok(found)
}

/// Whether a list read `age` seconds ago wants reading again.
fn stale(age: i64, highlighted_missing: bool) -> bool {
    age > OLD || (highlighted_missing && age > MISSING)
}

fn read_behind(tv: &Tv, page: &Page) {
    let source = page.source();
    let mut tried = TRIED.lock().unwrap_or_else(PoisonError::into_inner);
    // one at a time, and a TV that couldn't isn't asked again at once
    if tried.as_ref().is_some_and(|(s, t)| *s == source && t.elapsed() < Duration::from_secs(120)) || READING.swap(true, Ordering::SeqCst) {
        return;
    }
    *tried = Some((source, Instant::now()));
    let (tv, page) = (Tv { ip: tv.ip.clone() }, page.clone());
    std::thread::spawn(move || {
        if let Err(e) = read(&tv, &page) {
            tveee_core::tlog!("iPlayer: list not read again: {e}");
        }
        READING.store(false, Ordering::SeqCst);
    });
}

fn key_of(page: &Page, at: i64) -> String {
    format!("{KEY}:{}@{at}", page.source())
}

/// `page`'s list's key: another one each time it's been read, so that an
/// open list takes up the new one.
pub fn key(tv: &Tv, page: &Page) -> String {
    key_of(page, kept(tv, page).map_or(0, |k| k.at))
}

/// `page`'s list, `highlighted` being the page's: what's kept (read again
/// behind it if old), else read now.
pub fn list(tv: &Tv, page: &Page, highlighted: Option<&str>) -> Result<ContextList> {
    let had = match kept(tv, page) {
        Some(k) => k,
        None => {
            let cards = read(tv, page)?;
            kept(tv, page).unwrap_or(Kept { source: page.source(), at: now(), cards })
        }
    };
    let age = now() - had.at;
    // (a highlight on something that isn't listed, a tab say, is no news)
    let missing = highlighted.is_some_and(|h| (h.contains(':') || programme_id(h)) && !had.cards.iter().any(|c| c.id == h));
    if stale(age, missing) {
        read_behind(tv, page);
    }
    let mut l = to_list(&had.cards, highlighted);
    l.key = key_of(page, had.at);
    // a programme's page is headed by its name
    if let (Page::Programme { .. }, Some(first)) = (page, had.cards.first()) {
        l.title.clone_from(&first.section);
    }
    if age > OLD {
        l.title = format!("{} (read {} ago)", l.title, ago(age));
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
    fn knows_the_pages_that_list_programmes() {
        assert_eq!(Page::of("https://x/tap/telly/iplayer?origin=portal#hero:a:0:card"), Some(Page::Home));
        let page = Page::of("https://x/tap/telly/iplayer/programme/m002zl60/m002zl60-structural-1-m002zl64?origin=portal#cta:m002zl67");
        assert_eq!(page, Some(Page::Programme { id: "m002zl60".into(), tab: Some("m002zl60-structural-1-m002zl64".into()) }));
        assert_eq!(Page::of("https://x/tap/iplayer?origin=portal"), None);
        assert_eq!(Page::of("https://x/tap/telly/iplayer/playback/m002zl67"), None);
    }

    #[test]
    fn lists_a_programmes_episodes() {
        const PAGE: &str = r#"<node resource-id="m002zl60-title" content-desc="Blue Planet III" />
<node resource-id="cta:m002zl67" content-desc="Blue Planet III Series 1: 1. Tropical Seas · 58 mins Start watching" />
<node resource-id="trailer:m002zl60" content-desc="Watch Trailer" />
<node resource-id="m002zl60-structural-1-m002zl64" content-desc="Series 1" />
<node resource-id="programme-grid" content-desc="" />
<node resource-id="programme-grid:row_0" content-desc="" />
<node resource-id="m002zl67" content-desc="58 mins 1. Tropical Seas A look." />
<node resource-id="m0032vwc" content-desc="59 mins 2. Open Ocean How." />"#;
        let found = episodes(PAGE, "m002zl60", Some("m002zl60-structural-1-m002zl64"));
        let seen: Vec<(&str, &str, Option<&str>)> = found.iter().map(|c| (c.section.as_str(), c.label.as_str(), c.meta.as_deref())).collect();
        assert_eq!(
            seen,
            [
                ("Blue Planet III", "Series 1: 1. Tropical Seas · 58 mins Start watching", None),
                ("Series 1", "1. Tropical Seas A look.", Some("58 mins")),
                ("Series 1", "2. Open Ocean How.", Some("59 mins")),
            ]
        );
        // another programme's page: not this one's list
        assert!(episodes(PAGE, "b0000000", None).is_empty());
    }
}
