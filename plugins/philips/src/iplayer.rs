//! iPlayer's "Select who's watching" screen as a list. The NetTV browser
//! can't be debugged, so: the TV's log says which page is up and which
//! profile is highlighted (the address's `#avatar-<id>`), and Android's
//! accessibility dump has the names. Choosing one walks the highlight there
//! with the arrows, and presses OK only once the log says it arrived.

use std::sync::Mutex;
use std::time::{Duration, Instant};
use tveee_core::error::{Result, failed};
use tveee_core::more::Go;
use tveee_core::provider::{ContextList, ListItem, ListPlace};
use tveee_core::tv::Tv;

const SELECTION: &str = "/iplayer/account/manage/selection";
/// An item's link: this, then the profile's id.
const LINK: &str = "iplayer-profile:";
const KEY: &str = "iplayer-profiles";
const LEFT: u32 = 21;
const RIGHT: u32 = 22;
const OK: u32 = 23;

/// The profiles as last read, left to right: the dump takes the TV several
/// seconds, and they don't move.
static SEEN: Mutex<Vec<Profile>> = Mutex::new(Vec::new());

/// A profile on the screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    /// The page's id for its button: "avatar-2250331".
    pub id: String,
    /// The name under it.
    pub name: String,
    /// Whether it's highlighted.
    pub focused: bool,
}

/// The address of the last page the log says finished loading.
pub fn last_page(log: &str) -> Option<&str> {
    log.lines().rev().find_map(|l| l.split_once("onPageFinished(): url=")?.1.split_whitespace().next())
}

/// Whether `url` is the profile screen, and what's highlighted on it (the
/// address says once something is).
pub fn selection(url: &str) -> Option<Option<&str>> {
    let (page, fragment) = url.split_once('#').map_or((url, None), |(p, f)| (p, Some(f)));
    page.split('?').next()?.ends_with(SELECTION).then_some(fragment)
}

fn attribute(node: &str, name: &str) -> Option<String> {
    let value = node.split_once(&format!(" {name}=\""))?.1.split('"').next()?;
    Some(value.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&"))
}

/// The profiles in a `uiautomator dump`, left to right: each has a button
/// `avatar-<id>` and its name in `avatar-label-<id>`. Not the buttons that
/// add one. (The dump can hold other pages' leftovers: only these ids count.)
pub fn profiles(dump: &str) -> Vec<Profile> {
    let nodes: Vec<&str> = dump.split("<node").collect();
    let by_id = |id: &str| nodes.iter().find(|n| attribute(n, "resource-id").as_deref() == Some(id));
    nodes
        .iter()
        .filter_map(|n| {
            let id = attribute(n, "resource-id")?;
            let own = id.strip_prefix("avatar-")?;
            if own.starts_with("label-") || own.starts_with("add-") {
                return None;
            }
            let name = attribute(by_id(&format!("avatar-label-{own}"))?, "content-desc")?;
            let focused = attribute(n, "focused").as_deref() == Some("true");
            Some(Profile { id, name, focused })
        })
        .collect()
}

fn page(tv: &Tv) -> Result<Option<String>> {
    // by tag over the whole buffer: a page left idle soon isn't among the
    // latest lines
    let log = tv.shell(&["logcat -b main -d -s BrowserViewClient | grep 'onPageFinished' | tail -n 1; true"])?;
    Ok(last_page(&log).map(str::to_string))
}

fn on_screen(tv: &Tv) -> Result<Vec<Profile>> {
    const FILE: &str = "/sdcard/tveee-ui.xml";
    let dump = tv.shell(&[&format!("uiautomator dump {FILE} >/dev/null 2>&1 && cat {FILE}; rm -f {FILE}")])?;
    let found = profiles(&dump);
    if let Ok(mut seen) = SEEN.lock() {
        seen.clone_from(&found);
    }
    Ok(found)
}

/// Where the list is: on the profile screen, with what's highlighted.
pub fn place(tv: &Tv) -> Result<Option<ListPlace>> {
    let url = page(tv)?;
    let Some(highlighted) = url.as_deref().and_then(selection) else { return Ok(None) };
    Ok(Some(ListPlace { key: KEY.into(), focus_id: highlighted.unwrap_or_default().into(), ..Default::default() }))
}

/// The profiles as a list.
pub fn to_list(found: &[Profile]) -> ContextList {
    ContextList {
        title: "Who's watching".into(),
        kind: "profiles",
        key: KEY.into(),
        at: found.iter().position(|p| p.focused),
        items: found
            .iter()
            .map(|p| ListItem { id: p.id.clone(), label: p.name.clone(), meta: None, folder: false, section: None, go: Go::Link(format!("{LINK}{}", p.id)) })
            .collect(),
        ..Default::default()
    }
}

/// The list, when the profile screen is up.
pub fn list(tv: &Tv) -> Result<Option<ContextList>> {
    if page(tv)?.as_deref().and_then(selection).is_none() {
        return Ok(None);
    }
    let found = on_screen(tv)?;
    Ok((!found.is_empty()).then(|| to_list(&found)))
}

/// The arrow presses from the profile `from` to `id`: which, how many.
pub fn steps(found: &[Profile], from: &str, id: &str) -> Option<(u32, usize)> {
    let from = found.iter().position(|p| p.id == from)?;
    let to = found.iter().position(|p| p.id == id)?;
    Some((if to < from { LEFT } else { RIGHT }, to.abs_diff(from)))
}

/// Choose the profile an item's link names; None: not one of these links.
pub fn choose(tv: &Tv, link: &str) -> Option<Result<String>> {
    link.strip_prefix(LINK).map(|id| walk_to(tv, id))
}

/// What the log says is highlighted on the profile screen; Err: it isn't up.
fn highlighted(tv: &Tv) -> Result<Option<String>> {
    match page(tv)?.as_deref().and_then(selection) {
        Some(h) => Ok(h.map(str::to_string)),
        None => failed("iPlayer isn't asking who's watching any more"),
    }
}

fn walk_to(tv: &Tv, id: &str) -> Result<String> {
    let at = highlighted(tv)?;
    let mut found = SEEN.lock().map(|s| s.clone()).unwrap_or_default();
    let mut way = at.as_deref().and_then(|from| steps(&found, from, id));
    // not read yet, or the log doesn't say: look
    if way.is_none() {
        found = on_screen(tv)?;
        way = found.iter().find(|p| p.focused).and_then(|p| steps(&found, &p.id, id));
    }
    let Some((arrow, n)) = way else { return failed("highlight a profile on the TV first, then choose again") };
    for _ in 0..n {
        tv.keyevent(arrow)?;
        std::thread::sleep(Duration::from_millis(400));
    }
    // OK only where it was meant: after moving, once the log says so
    if n > 0 {
        let until = Instant::now() + Duration::from_secs(10);
        while highlighted(tv)?.as_deref() != Some(id) {
            if Instant::now() >= until {
                return failed("the TV's highlight didn't get to that profile: nothing chosen");
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    }
    tv.keyevent(OK)?;
    let name = found.iter().find(|p| p.id == id).map_or(id, |p| p.name.as_str());
    Ok(format!("chose {name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUMP: &str = r#"<node resource-id="playback-scrubbar" content-desc="Progress bar" focused="false" />
<node index="0" text="" resource-id="avatar-d35883dc-6216" class="android.widget.Button" content-desc="Ann Select who&apos;s watching...." focused="false">
<node index="1" resource-id="avatar-label-d35883dc-6216" content-desc="Ann" focused="false" /></node>
<node index="0" resource-id="avatar-2250331" content-desc="Bo &amp; Co Select who&apos;s watching...." focused="true">
<node index="1" resource-id="avatar-label-2250331" content-desc="Bo &amp; Co" focused="false" /></node>
<node resource-id="edit-Bo" content-desc="Edit Bo" focused="false" />
<node resource-id="avatar-add-profile" content-desc="Add child" focused="false">
<node resource-id="avatar-label-add-profile" content-desc="Add child" focused="false" /></node>"#;

    #[test]
    fn reads_the_profiles_and_not_the_add_buttons() {
        let found = profiles(DUMP);
        let seen: Vec<(&str, &str, bool)> = found.iter().map(|p| (p.id.as_str(), p.name.as_str(), p.focused)).collect();
        assert_eq!(seen, [("avatar-d35883dc-6216", "Ann", false), ("avatar-2250331", "Bo & Co", true)]);
        assert_eq!(to_list(&found).at, Some(1));
        assert_eq!(steps(&found, "avatar-2250331", "avatar-d35883dc-6216"), Some((LEFT, 1)));
        assert_eq!(steps(&found, "avatar-2250331", "avatar-2250331"), Some((RIGHT, 0)));
        assert_eq!(steps(&found, "avatar-2250331", "avatar-gone"), None);
    }

    #[test]
    fn knows_the_profile_screen_from_the_log() {
        let log = "I/BrowserViewClient( 1): onPageStarted(): url=https://x/tap/telly/iplayer?origin=portal\n\
                   I/BrowserViewClient( 1): onPageFinished(): url=https://x/tap/telly/iplayer/account/manage/selection?origin=portal#avatar-2250331 mErrorReceived=false\n";
        let url = last_page(log).unwrap();
        assert_eq!(selection(url), Some(Some("avatar-2250331")));
        assert_eq!(selection("https://x/tap/telly/iplayer/account/manage/selection?origin=portal"), Some(None));
        assert_eq!(selection("https://x/tap/telly/iplayer?origin=portal#hero:a:0:card"), None);
    }
}
