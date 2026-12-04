//! iPlayer's pages as lists, read from Android's accessibility dump. One
//! reading serves every page: an entry is any node whose id holds one of the
//! BBC's programme ids (`<row's id>:<programme>:<row>:<column>` on the home
//! screen, `cta:<episode>` on a play button, the bare id in a grid of
//! episodes), under the nearest heading: `<id>_title` of its row or of
//! something it's in, else the tab the address names.
//! The dump can take a loaded TV most of a minute, so the list is kept
//! (`tveee_core::store`): shown at once, and read again in the background
//! when it's getting old.
//! Choosing an entry walks the TV's highlight to it with the arrows, as the
//! log reports each move, and presses OK only once it's there.

use crate::iplayer::attribute;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tveee_core::error::{Result, failed};
use tveee_core::more::Go;
use tveee_core::provider::{ContextList, ListItem};
use tveee_core::store;
use tveee_core::tv::Tv;

/// A page of iPlayer's that may list programmes: its path after
/// `/tap/telly/iplayer` ("" for the home screen,
/// "programme/m002zl60/..." for a programme's).
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    /// That path.
    pub path: String,
}

impl Page {
    /// The page at `url`, if it's one of iPlayer's that may: not the ones
    /// about who's watching, nor the player.
    pub fn of(url: &str) -> Option<Page> {
        let path = url.split(['?', '#']).next()?;
        let rest = path.split_once("/tap/telly/iplayer")?.1;
        if !(rest.is_empty() || rest.starts_with('/')) {
            return None;
        }
        let path = rest.trim_matches('/');
        let first = path.split('/').next().unwrap_or_default();
        (!["account", "playback"].contains(&first)).then(|| Page { path: path.into() })
    }

    /// The programme this is the page of, if it's one's.
    fn programme(&self) -> Option<&str> {
        self.path.strip_prefix("programme/")?.split('/').next()
    }

    /// What the store keeps its list as.
    fn source(&self) -> String {
        if self.path.is_empty() { "iplayer".into() } else { format!("iplayer:{}", self.path) }
    }
}

/// Whether `id` looks like one of the BBC's programme ids ("m002zl67").
fn programme_id(id: &str) -> bool {
    let b = id.as_bytes();
    b.len() >= 8 && b[0].is_ascii_lowercase() && b[1].is_ascii_digit() && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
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

/// The way back's id.
const BACK: &str = "back";
const KEY_BACK: u32 = 4;
const UP: u32 = 19;
const DOWN: u32 = 20;
const LEFT: u32 = 21;
const RIGHT: u32 = 22;
const OK: u32 = 23;
/// How long a page or its highlight gets to change, and how often it's asked.
const SETTLE: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(300);
const READY: Duration = Duration::from_millis(1500);
/// Arrow presses at most on the way to an entry.
const PRESSES: u32 = 40;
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
        .map(|i| Card { id: i.ident, section: i.section, label: i.label, meta: i.meta, at: i.at })
        .collect();
    Ok((!cards.is_empty()).then_some(Kept { source: source.into(), at, cards }))
}

/// Keep `page`'s `cards`, read just now.
pub fn keep(tv: &Tv, page: &Page, cards: &[Card]) {
    let source = page.source();
    let items: Vec<store::Item> =
        cards.iter().map(|c| store::Item { ident: c.id.clone(), section: c.section.clone(), label: c.label.clone(), meta: c.meta.clone(), at: c.at }).collect();
    if let Err(e) = store::open().and_then(|mut db| store::save_items(&mut db, &tv.ip, &source, &items)) {
        tveee_core::tlog!("iPlayer: list not saved: {e}");
    }
    *KEPT.lock().unwrap_or_else(PoisonError::into_inner) = Some(Kept { source, at: now(), cards: cards.to_vec() });
}

fn read(tv: &Tv, page: &Page) -> Result<Vec<Card>> {
    let found = cards(&crate::iplayer::dump_screen(tv)?, page);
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
    // a card on the home screen opens a page, whose list follows; elsewhere
    // there's the way back
    if page.path.is_empty() {
        l.items.iter_mut().for_each(|i| i.folder = true);
    } else {
        add_back(&mut l);
    }
    // a programme's page is headed by its name (its play button's heading)
    if let (Some(_), Some(first)) = (page.programme(), had.cards.first()) {
        l.title.clone_from(&first.section);
    }
    if age > OLD {
        l.title = format!("{} (read {} ago)", l.title, ago(age));
    }
    Ok(l)
}

/// The way back, as the list's first item and as its "up" (←).
fn add_back(l: &mut ContextList) {
    let go = Go::Link(format!("{LINK}{BACK}"));
    l.items.insert(0, ListItem { id: BACK.into(), label: "‹ Back".into(), meta: None, folder: true, section: None, go: go.clone() });
    // on the app's highlight, else past the way back
    l.at = Some(l.at.map_or(1, |at| at + 1).min(l.items.len() - 1));
    l.up = Some(("iplayer-back".into(), go));
}

/// The highlight a page's address names.
fn highlight(url: &str) -> Option<&str> {
    url.split_once('#').map(|(_, f)| f).filter(|f| !f.is_empty())
}

/// `page`'s address once it has drawn (it names a highlight then), if it
/// hasn't been read before: a dump of a page still coming up is no use.
pub(crate) fn drawn(tv: &Tv, page: &Page, url: String) -> Result<String> {
    if highlight(&url).is_some() || kept(tv, page).is_some() {
        return Ok(url);
    }
    let until = Instant::now() + SETTLE;
    let mut url = url;
    while highlight(&url).is_none() && Instant::now() < until {
        std::thread::sleep(POLL);
        match crate::iplayer::page(tv)? {
            Some(now) if Page::of(&now).as_ref() == Some(page) => url = now,
            _ => break,
        }
    }
    Ok(url)
}

/// The arrow that takes the highlight a step from `from` towards `to` (row,
/// column). From somewhere that isn't an entry (a tab, a button between):
/// up if `to` is the topmost, else down.
pub fn step(from: Option<(u32, u32)>, to: (u32, u32), topmost: bool) -> u32 {
    match from {
        None if topmost => UP,
        None => DOWN,
        Some((row, _)) if row > to.0 => UP,
        Some((row, _)) if row < to.0 => DOWN,
        Some((_, column)) if column > to.1 => LEFT,
        Some(_) => RIGHT,
    }
}

/// The arrow out of somewhere known that [`step`] would get wrong: the side
/// menu (opened by a Left too many: the featured cards move on their own)
/// closes to the right, and the featured ones' watchlist button is above
/// their cards.
pub fn way_out(highlighted: &str) -> Option<u32> {
    if highlighted.starts_with("primary-nav") { Some(RIGHT) } else { (highlighted.starts_with("hero:") && highlighted.ends_with(":add")).then_some(DOWN) }
}

/// Walk the TV's highlight to entry `id` of the page it's on.
pub fn walk(tv: &Tv, id: &str) -> Result<()> {
    let here = || -> Result<(Page, Option<String>)> {
        let url = crate::iplayer::page(tv)?.unwrap_or_default();
        let Some(page) = Page::of(&url) else { return failed("iPlayer isn't on a page with programmes any more") };
        Ok((page, highlight(&url).map(str::to_string)))
    };
    let (page, mut at) = here()?;
    let cards = kept(tv, &page).map(|k| k.cards).unwrap_or_default();
    let Some(to) = cards.iter().find(|c| c.id == id) else { return failed("the TV has moved to another page: nothing chosen") };
    let topmost = cards.first().is_some_and(|c| c.id == id);
    for _ in 0..PRESSES {
        if at.as_deref() == Some(id) {
            return Ok(());
        }
        let from = at.as_deref().and_then(|h| cards.iter().find(|c| c.id == h).map(|c| c.at).or_else(|| place_of(h)));
        // no highlight to go by: pressing blind could end up anywhere
        let Some(h) = at.as_deref() else { return failed("highlight something on the TV first, then choose again") };
        tv.keyevent(way_out(h).unwrap_or_else(|| step(from, to.at, topmost)))?;
        let until = Instant::now() + SETTLE;
        loop {
            std::thread::sleep(POLL);
            let (now, highlighted) = here()?;
            if now != page {
                return failed("the TV left the page on the way: nothing chosen");
            }
            if highlighted.is_some() && highlighted != at {
                at = highlighted;
                break;
            }
            if Instant::now() >= until {
                return failed("the TV's highlight stopped short of it: nothing chosen");
            }
        }
    }
    failed("couldn't get the TV's highlight to it: nothing chosen")
}

/// Wait (a while) for the TV to leave `before`, and for the page it comes
/// to, if it's one with a list, to have drawn. Whether it left.
fn moved_from(tv: &Tv, before: Option<&Page>) -> Result<bool> {
    let until = Instant::now() + SETTLE;
    let mut left = false;
    while Instant::now() < until {
        std::thread::sleep(POLL);
        let url = crate::iplayer::page(tv)?.unwrap_or_default();
        let now = Page::of(&url);
        left = now.as_ref() != before;
        if left && (now.is_none() || highlight(&url).is_some()) {
            // it takes keys a moment after it has drawn
            std::thread::sleep(READY);
            break;
        }
    }
    Ok(left)
}

/// Do what the list's item `id` says: go back, or walk to the entry and
/// press OK.
pub fn choose(tv: &Tv, id: &str) -> Result<String> {
    let before = crate::iplayer::page(tv)?.as_deref().and_then(Page::of);
    if id == BACK {
        tv.keyevent(KEY_BACK)?;
        return if moved_from(tv, before.as_ref())? { Ok("went back".into()) } else { failed("pressed back, but the TV stayed on the page") };
    }
    walk(tv, id)?;
    tv.keyevent(OK)?;
    if !moved_from(tv, before.as_ref())? {
        return failed("pressed OK on it, but the TV stayed on the page: choose it again");
    }
    let name = before.and_then(|p| kept(tv, &p)).and_then(|k| k.cards.into_iter().find(|c| c.id == id)).map_or_else(|| id.to_string(), |c| c.label);
    Ok(format!("chose {}", name.chars().take(50).collect::<String>()))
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

/// A node of a dump: its id, what it says, and the ids of what it's in,
/// outermost first.
struct Node {
    id: String,
    says: String,
    within: Vec<String>,
    /// Its top and left on the page.
    corner: (u32, u32),
}

/// The top and left of bounds written "[left,top][right,bottom]".
fn corner(bounds: &str) -> Option<(u32, u32)> {
    let (left, top) = bounds.strip_prefix('[')?.split_once(']')?.0.split_once(',')?;
    Some((top.parse().ok()?, left.parse().ok()?))
}

/// Each node of a dump, in order. (A `<` or `>` in what a node says is
/// written as `&lt;`, `&gt;`: tags can be told apart by them.)
fn nodes(dump: &str) -> Vec<Node> {
    let mut within: Vec<String> = Vec::new();
    let mut found = Vec::new();
    for tag in dump.split('<') {
        if tag.starts_with("/node") {
            within.pop();
            continue;
        }
        if !tag.starts_with("node") {
            continue;
        }
        let id = attribute(tag, "resource-id").unwrap_or_default();
        found.push(Node {
            id: id.clone(),
            says: attribute(tag, "content-desc").unwrap_or_default(),
            within: within.clone(),
            corner: attribute(tag, "bounds").and_then(|b| corner(&b)).unwrap_or_default(),
        });
        if !tag.trim_end().ends_with("/>") {
            within.push(id);
        }
    }
    found
}

/// The programme id a node's id holds, if it's an entry: not the button that
/// adds it to the watchlist, nor its trailer's.
fn entry(id: &str) -> Option<&str> {
    if id.starts_with("trailer:") || id.ends_with(":add") {
        return None;
    }
    id.split(':').find(|part| programme_id(part))
}

/// Where an id puts its entry, if it says: row (0: the featured ones) and
/// column.
fn place_of(id: &str) -> Option<(u32, u32)> {
    match id.split(':').collect::<Vec<_>>().as_slice() {
        ["hero", _, column, "card"] => Some((0, column.parse().ok()?)),
        [_, _, row, column] => Some((row.parse().ok()?, column.parse().ok()?)),
        _ => None,
    }
}

/// The entries in a `uiautomator dump` of `page`. None if it's a
/// programme's page and the dump is of another.
pub fn cards(dump: &str, page: &Page) -> Vec<Card> {
    let nodes = nodes(dump);
    let said = |id: &str| nodes.iter().find(|n| n.id == id && !n.says.is_empty()).map(|n| n.says.trim_end_matches('.').to_string());
    let name = page.programme().and_then(|p| said(&format!("{p}-title")));
    if page.programme().is_some() && name.is_none() {
        return Vec::new();
    }
    let tab = page.path.rsplit('/').next().filter(|t| !t.is_empty()).and_then(said);
    let heading = |n: &Node, row_id: &str| {
        let own = std::iter::once(row_id).chain(n.within.iter().rev().map(String::as_str));
        own.filter(|id| !id.is_empty()).find_map(|id| said(&format!("{id}_title"))).unwrap_or_else(|| match row_id {
            "hero" => "Featured".into(),
            "cta" => name.clone().unwrap_or_else(|| "Play".into()),
            _ => tab.clone().unwrap_or_else(|| "Programmes".into()),
        })
    };
    let mut found: Vec<Card> = nodes
        .iter()
        .filter(|n| !n.says.is_empty())
        .filter_map(|n| {
            entry(&n.id)?;
            let row_id = n.id.split_once(':').map_or("", |(r, _)| r);
            let mut text = n.says.trim();
            // the featured ones say "Title. Blurb. ...": the title will do
            // (the one showing says it's a slideshow first, while it is one)
            if row_id == "hero" {
                text = text.strip_prefix("Automatic slideshow. ").unwrap_or(text);
                text = text.split(". ").next().unwrap_or(text);
            }
            // a play button repeats the page's name
            if let Some(name) = name.as_deref().filter(|_| row_id == "cta") {
                text = text.strip_prefix(name).unwrap_or(text).trim();
            }
            let (label, meta) = split_length(text);
            let at = place_of(&n.id).unwrap_or(n.corner);
            (!label.is_empty()).then(|| Card { id: n.id.clone(), section: heading(n, row_id), label: label.into(), meta: meta.map(str::to_string), at })
        })
        .collect();
    // by row and column where the ids say, else as the page has them
    found.sort_by_key(|c| c.at);
    let mut seen = std::collections::HashSet::new();
    found.retain(|c| seen.insert(c.id.clone()));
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
<node resource-id="hero:m002zl60:0:card" content-desc="Automatic slideshow. Blue Planet III. Venture deeper." />
<node resource-id="watching:m00328sr:3:1" content-desc="Next episode Only Connect" />"#;

    fn page(url: &str) -> Page {
        Page::of(url).expect("a page")
    }

    #[test]
    fn lists_the_cards_under_their_headings_in_page_order() {
        let found = cards(DUMP, &page("https://x/tap/telly/iplayer?origin=portal"));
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
    fn takes_a_heading_from_what_an_entry_is_in() {
        const NESTED: &str = r#"<node resource-id="box" content-desc="">
<node resource-id="box_title" content-desc="Comedy" />
<node resource-id="list" content-desc=""><node resource-id="m0000001" content-desc="One" /></node>
</node>
<node resource-id="m0000002" content-desc="Two &lt;b&gt;" />"#;
        let found = cards(NESTED, &page("https://x/tap/telly/iplayer/categories/comedy"));
        let seen: Vec<(&str, &str)> = found.iter().map(|c| (c.section.as_str(), c.label.as_str())).collect();
        assert_eq!(seen, [("Comedy", "One"), ("Programmes", "Two <b>")]);
    }

    #[test]
    fn steps_towards_an_entry() {
        // the play button, then a grid of three across
        let (cta, first, fifth) = ((352, 56), (662, 64), (990, 422));
        assert_eq!(step(Some(cta), fifth, false), DOWN);
        assert_eq!(step(Some(first), fifth, false), DOWN);
        assert_eq!(step(Some((990, 64)), fifth, false), RIGHT);
        assert_eq!(step(Some((990, 780)), fifth, false), LEFT);
        assert_eq!(step(Some(fifth), cta, true), UP);
        // on a tab or a button between: not an entry
        assert_eq!((step(None, cta, true), step(None, fifth, false)), (UP, DOWN));
        assert_eq!(corner("[64,990][1280,720]"), Some((990, 64)));
        assert_eq!((way_out("primary-nav:home"), way_out("hero:m0000001:0:add"), way_out("add-button")), (Some(RIGHT), Some(DOWN), None));
    }

    #[test]
    fn offers_the_way_back_off_the_home_screen() {
        let card = Card { id: "m0000001".into(), section: "S".into(), label: "One".into(), meta: None, at: (1, 1) };
        let mut l = to_list(std::slice::from_ref(&card), None);
        add_back(&mut l);
        assert_eq!((l.items[0].label.as_str(), l.items[0].folder, l.items.len(), l.at), ("‹ Back", true, 2, Some(1)));
        assert!(l.up.is_some());
    }

    #[test]
    fn knows_when_to_read_again() {
        assert!(!stale(30, true) && !stale(300, false));
        assert!(stale(90, true) && stale(700, false));
        assert_eq!((ago(700), ago(7200), ago(200_000)), ("11 min".into(), "2 h".into(), "2 days".into()));
    }

    #[test]
    fn knows_the_pages_that_may_list_programmes() {
        assert_eq!(page("https://x/tap/telly/iplayer?origin=portal#hero:a:0:card").path, "");
        assert_eq!(page("https://x/tap/telly/iplayer/programme/m002zl60/tab?origin=portal#cta:m002zl67").path, "programme/m002zl60/tab");
        assert_eq!(page("https://x/tap/telly/iplayer/categories").path, "categories");
        for not in ["/tap/iplayer?origin=portal", "/tap/telly/iplayer/playback/m002zl67", "/tap/telly/iplayer/account/manage/selection", "/tap/telly/iplayerx"]
        {
            assert_eq!(Page::of(&format!("https://x{not}")), None, "{not}");
        }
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
        let found = cards(PAGE, &page("https://x/tap/telly/iplayer/programme/m002zl60/m002zl60-structural-1-m002zl64"));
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
        assert!(cards(PAGE, &page("https://x/tap/telly/iplayer/programme/b0000000")).is_empty());
    }
}
