//! iPlayer's "Select who's watching" screen as a list. The NetTV browser
//! can't be debugged, so: the TV's log says which page is up and which
//! profile is highlighted (the address's `#avatar-<id>`), and Android's
//! accessibility dump has the names. Choosing one walks the highlight there
//! with the arrows, and presses OK only once the log says it arrived.
//! While the browser is in front the ui follows that log ([`follow`]): the
//! screen is noticed as it comes up, and the names are read ready for it
//! (or, with the option, the highlighted profile is opened as iPlayer
//! starts). The same list shows the home screen's programmes there
//! ([`crate::iplayer_browse`]).

use std::io::BufRead;
use std::sync::{Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant};
use tveee_core::error::{Error, Result, failed};
use tveee_core::more::Go;
use tveee_core::provider::{ContextList, ListItem, ListPlace};
use tveee_core::tv::Tv;
use tveee_core::tvlogs::log_time;

use crate::iplayer_browse as browse;

const SELECTION: &str = "/iplayer/account/manage/selection";
/// An item's link: this, then the profile's id.
const LINK: &str = "iplayer-profile:";
const KEY: &str = "iplayer-profiles";
const LEFT: u32 = 21;
const RIGHT: u32 = 22;
const OK: u32 = 23;

/// The profiles as last read, left to right: the dump takes the TV several
/// seconds at best, and they don't move. Kept for next time too
/// ([`remembered`]).
static SEEN: Mutex<Vec<Profile>> = Mutex::new(Vec::new());
/// Seconds the TV gets to dump the screen: it can hang for minutes.
const DUMP_LIMIT: u32 = 60;
/// The home screen's cards, and when they were read.
static CARDS: Mutex<Option<(Instant, Vec<browse::Card>)>> = Mutex::new(None);
/// How long they're taken as still what's there.
const CARDS_KEPT: Duration = Duration::from_secs(600);
/// Held while the screen is read: two dumps at once fail.
static DUMP: Mutex<()> = Mutex::new(());
/// What the log being followed last said; None when it isn't followed.
static LIVE: Mutex<Option<Pages>> = Mutex::new(None);
/// The arrival OK was last pressed for.
static OPENED: Mutex<Option<u32>> = Mutex::new(None);

/// iPlayer's profile page this soon after its start link: it's starting,
/// not being asked to change profile.
const STARTING: u32 = 45;
/// Older than this, an arrival read from the log's past isn't acted on.
const FRESH: u32 = 30;
/// Still on the profile page this long when its profile was to be opened:
/// that didn't happen, so ask after all.
const GIVE_UP: Duration = Duration::from_secs(8);
/// The arrival the list is being held back for, and since when.
static HELD: Mutex<Option<(u32, Instant)>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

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

/// Attribute `name` of a dump's `<node ...`.
pub(crate) fn attribute(node: &str, name: &str) -> Option<String> {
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

/// Seconds since midnight in a `logcat -v time` line (or `date +%T`).
pub fn clock_of(line: &str) -> Option<u32> {
    let time = line.split_whitespace().find(|w| w.len() >= 8 && w.as_bytes()[2] == b':' && w.as_bytes()[5] == b':')?;
    let part = |at: usize| time.get(at..at + 2)?.parse::<u32>().ok();
    Some(part(0)? * 3600 + part(3)? * 60 + part(6)?)
}

fn since(then: u32, now: u32) -> u32 {
    (now + 86400 - then) % 86400
}

/// Where the browser's pages have got to, from its log lines in turn.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Pages {
    /// The last page that finished loading.
    pub url: String,
    /// When iPlayer's start link loaded, until its profile page does.
    started: Option<u32>,
    /// While on the profile page: when it came up, and whether as part of
    /// iPlayer starting.
    pub arrived: Option<(u32, bool)>,
}

impl Pages {
    /// Take in a log line; whether it was a page loading.
    pub fn read(&mut self, line: &str) -> bool {
        let (Some(url), Some(at)) = (last_page(line), clock_of(line)) else { return false };
        if url.split('?').next().is_some_and(|p| p.ends_with("/tap/iplayer")) {
            self.started = Some(at);
        }
        if selection(url).is_some() {
            if self.arrived.is_none() {
                self.arrived = Some((at, self.started.take().is_some_and(|s| since(s, at) <= STARTING)));
            }
        } else {
            self.arrived = None;
        }
        self.url = url.to_string();
        true
    }

    /// The highlighted profile to open without asking: iPlayer starting,
    /// with a profile (not a button that adds one) highlighted.
    pub fn to_open(&self) -> Option<&str> {
        let (_, true) = self.arrived? else { return None };
        selection(&self.url)?.filter(|id| id.strip_prefix("avatar-").is_some_and(|i| !i.starts_with("add-")))
    }
}

fn opens_current() -> bool {
    tveee_core::options::get(tveee_core::options::IPLAYER_PROFILE)
}

/// The profile page's arrival, if the ui should offer its list.
pub fn asking() -> Option<String> {
    let live = lock(&LIVE);
    let (at, starting) = live.as_ref()?.arrived?;
    let held = starting && opens_current() && {
        let mut held = lock(&HELD);
        if held.is_none_or(|(a, _)| a != at) {
            *held = Some((at, Instant::now()));
        }
        held.is_some_and(|(_, since)| since.elapsed() < GIVE_UP)
    };
    (!held).then(|| format!("{KEY}@{at}"))
}

/// Whether a page that came up at `at` is recent at `clock` (both seconds
/// since midnight). The clock is read in whole seconds and may be a little
/// behind the log: "just after now" is recent too.
fn fresh(at: u32, clock: u32) -> bool {
    since(at, clock) <= FRESH || since(clock, at) <= FRESH
}

/// Follow the browser's page log until `go` says to stop, calling `changed`
/// as the profile page comes, goes or moves its highlight.
pub fn follow(tv: &Tv, changed: &dyn Fn(&str), go: &dyn Fn() -> bool) -> Result<()> {
    // the pages so far, read whole: streamed, the log's past comes in fits
    // and starts, and part of it would pass for where the browser is
    // (the time last: reading the log takes the TV seconds)
    let past = tv.shell(&["logcat -b main -v time -d -s BrowserViewClient | grep 'onPageFinished' | tail -n 40; date +%T"])?;
    let now = past.lines().last().and_then(clock_of).unwrap_or_default();
    let past: Vec<&str> = past.lines().filter(|l| log_time(l).is_some()).collect();
    let began = Instant::now();
    let mut pages = Pages::default();
    let mut news = false;
    for line in &past {
        news |= pages.read(line);
    }
    // then what comes after it
    let from = past.last().and_then(|l| log_time(l)).map_or_else(|| "1".to_string(), str::to_string);
    let mut child = tv.stream_adb(&["logcat", "-b", "main", "-v", "time", "-T", &from, "-s", "BrowserViewClient"])?;
    let Some(out) = child.stdout.take() else { return failed("can't read the TV's log") };
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(out).lines().map_while(std::result::Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let ended = loop {
        if !go() {
            break Ok(());
        }
        match rx.recv_timeout(Duration::from_millis(300)) {
            Ok(line) => news |= pages.read(&line),
            // a quiet moment: the log's past has all arrived, or a page has
            Err(mpsc::RecvTimeoutError::Timeout) if news => {
                news = false;
                let before = lock(&LIVE).replace(pages.clone()).unwrap_or_default();
                if pages.arrived.is_none() && before.arrived.is_none() {
                    continue;
                }
                let clock = (now + u32::try_from(began.elapsed().as_secs()).unwrap_or_default()) % 86400;
                match (pages.arrived, pages.to_open().filter(|_| opens_current())) {
                    (Some((at, _)), Some(_)) if fresh(at, clock) && lock(&OPENED).replace(at) != Some(at) => {
                        if let Err(e) = tv.keyevent(OK) {
                            break Err(e);
                        }
                        changed("iPlayer: opened the highlighted profile");
                    }
                    _ => {
                        // read the names ready for the list, once the page
                        // has drawn them (it highlights one): not before
                        let drawn = selection(&pages.url).flatten().is_some_and(|h| !remembered(tv).iter().any(|p| p.id == h));
                        if drawn {
                            let tv = Tv { ip: tv.ip.clone() };
                            std::thread::spawn(move || {
                                if let Err(e) = read_screen(&tv, |_| false) {
                                    tveee_core::tlog!("iPlayer: profiles not read ahead: {e}");
                                }
                            });
                        }
                        changed("iPlayer: profile page");
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break Err(Error::Failed("the TV's log stream ended".into())),
        }
    };
    *lock(&LIVE) = None;
    let _ = child.kill();
    let _ = child.wait();
    ended
}

fn page(tv: &Tv) -> Result<Option<String>> {
    if let Some(p) = lock(&LIVE).as_ref() {
        return Ok(Some(p.url.clone()));
    }
    // by tag over the whole buffer: a page left idle soon isn't among the
    // latest lines
    let log = tv.shell(&["logcat -b main -d -s BrowserViewClient | grep 'onPageFinished' | tail -n 1; true"])?;
    Ok(last_page(&log).map(str::to_string))
}

/// A line a profile: its id, a tab, its name.
pub fn format_profiles(found: &[Profile]) -> String {
    found.iter().map(|p| format!("{}\t{}\n", p.id, p.name.replace(['\t', '\n'], " "))).collect()
}

/// [`format_profiles`]' lines.
pub fn parse_profiles(text: &str) -> Vec<Profile> {
    text.lines().filter_map(|l| l.split_once('\t')).map(|(id, name)| Profile { id: id.into(), name: name.into(), focused: false }).collect()
}

fn cache(tv: &Tv) -> Option<std::path::PathBuf> {
    tveee_core::plugin::cache_path(&tv.ip).map(|p| p.with_extension("iplayer"))
}

/// The profiles read last, this time or before.
fn remembered(tv: &Tv) -> Vec<Profile> {
    let mut seen = lock(&SEEN);
    if seen.is_empty() {
        *seen = cache(tv).and_then(|f| std::fs::read_to_string(f).ok()).map(|t| parse_profiles(&t)).unwrap_or_default();
    }
    seen.clone()
}

fn remember(tv: &Tv, found: &[Profile]) {
    *lock(&SEEN) = found.to_vec();
    if let Some(f) = cache(tv) {
        if let Some(dir) = f.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(f, format_profiles(found));
    }
}

/// Android's accessibility dump of the screen (hold [`DUMP`]).
fn dump(tv: &Tv) -> Result<String> {
    const FILE: &str = "/sdcard/tveee-ui.xml";
    tv.shell(&[&format!("timeout {DUMP_LIMIT} uiautomator dump {FILE} >/dev/null 2>&1 && cat {FILE}; rm -f {FILE}")])
}

/// The home screen's list: the cards read lately if the highlighted one is
/// among them, else read off the screen.
fn programmes(tv: &Tv, highlighted: Option<&str>) -> Result<ContextList> {
    let _one = lock(&DUMP);
    let kept = lock(&CARDS).clone().filter(|(at, cards)| at.elapsed() < CARDS_KEPT && highlighted.is_none_or(|h| cards.iter().any(|c| c.id == h)));
    let found = match kept {
        Some((_, cards)) => cards,
        None => {
            let found = browse::cards(&dump(tv)?);
            if found.is_empty() {
                return failed("couldn't read the programmes off the screen (the TV may be busy): open the list again to retry");
            }
            *lock(&CARDS) = Some((Instant::now(), found.clone()));
            found
        }
    };
    Ok(browse::to_list(&found, highlighted))
}

/// Whether the profiles read before will do for the list: there are some,
/// and the highlighted one is among them. (No highlight is no reason to
/// read: the page has none as it comes up, and again once one is chosen.)
pub fn will_do(seen: &[Profile], highlighted: Option<&str>) -> bool {
    !seen.is_empty() && highlighted.is_none_or(|h| seen.iter().any(|p| p.id == h))
}

/// The profiles: those already read if `usable`, else read off the screen
/// (waiting for a read already going, which may do).
fn read_screen(tv: &Tv, usable: impl Fn(&[Profile]) -> bool) -> Result<Vec<Profile>> {
    let _one = lock(&DUMP);
    let seen = remembered(tv);
    if usable(&seen) {
        return Ok(seen);
    }
    let found = profiles(&dump(tv)?);
    if found.is_empty() {
        return failed("couldn't read the profiles off the screen (the TV may be busy): open the list again to retry");
    }
    remember(tv, &found);
    Ok(found)
}

/// Where the list is: on the profile or home screen, with what's highlighted.
pub fn place(tv: &Tv) -> Result<Option<ListPlace>> {
    let Some(url) = page(tv)? else { return Ok(None) };
    let (key, highlighted) = match selection(&url) {
        Some(h) => (KEY, h),
        None if browse::home(&url) => (browse::KEY, url.split_once('#').map(|(_, f)| f)),
        None => return Ok(None),
    };
    Ok(Some(ListPlace { key: key.into(), focus_id: highlighted.unwrap_or_default().into(), ..Default::default() }))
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

/// The list, when the profile screen or the home screen is up.
pub fn list(tv: &Tv) -> Result<Option<ContextList>> {
    let Some(url) = page(tv)? else { return Ok(None) };
    let Some(highlighted) = selection(&url) else {
        let highlighted = url.split_once('#').map(|(_, f)| f);
        return if browse::home(&url) { programmes(tv, highlighted).map(Some) } else { Ok(None) };
    };
    // those read before will do if the highlighted one is among them
    let mut found = read_screen(tv, |seen| will_do(seen, highlighted))?;
    if let Some(h) = highlighted {
        found.iter_mut().for_each(|p| p.focused = p.id == h);
    }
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
    if link.starts_with(browse::LINK) {
        return Some(Ok("choosing a programme isn't built yet: pick it with the TV's remote, or remote mode".into()));
    }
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
    let mut at = highlighted(tv)?;
    // a page just come up highlights one in a moment: that beats a dump
    let until = Instant::now() + Duration::from_secs(5);
    while at.is_none() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(300));
        at = highlighted(tv)?;
    }
    let mut found = remembered(tv);
    let mut way = at.as_deref().and_then(|from| steps(&found, from, id));
    // not read yet, or the log doesn't say: look
    if way.is_none() {
        found = read_screen(tv, |_| false)?;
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
                // they may have changed: read them afresh next time
                remember(tv, &[]);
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

    fn line(time: &str, url: &str) -> String {
        format!("12-04 {time} I/BrowserViewClient( 1): onPageFinished(): url=https://x{url} mErrorReceived=false")
    }

    #[test]
    fn tells_starting_from_changing_profile() {
        const PAGE: &str = "/tap/telly/iplayer/account/manage/selection?origin=portal";
        let mut p = Pages::default();
        assert!(p.read(&line("00:37:06.2", "/tap/iplayer?origin=portal")));
        p.read(&line("00:37:18.1", PAGE));
        assert_eq!((p.arrived.map(|a| a.1), p.to_open()), (Some(true), None));
        p.read(&line("00:37:19.1", &format!("{PAGE}#avatar-22")));
        assert_eq!(p.to_open(), Some("avatar-22"));
        p.read(&line("00:37:20.1", &format!("{PAGE}#avatar-add-adult")));
        assert_eq!(p.to_open(), None);
        // chosen, then back to change it: the question is the user's own
        p.read(&line("00:37:30.0", "/tap/telly/iplayer?origin=portal"));
        assert_eq!(p.arrived, None);
        p.read(&line("00:37:40.0", &format!("{PAGE}#avatar-22")));
        assert_eq!((p.arrived.map(|a| a.1), p.to_open()), (Some(false), None));
        assert!(!p.read("--------- beginning of main"));
        assert_eq!(since(86390, 5), 15);
        // the TV's clock a few seconds behind the line it logged is fine
        assert!(fresh(100, 96) && fresh(100, 120) && fresh(86390, 5));
        assert!(!fresh(100, 200) && !fresh(200, 100));
    }

    #[test]
    fn profiles_read_before_do_without_a_highlight() {
        let seen = profiles(DUMP);
        assert!(will_do(&seen, None) && will_do(&seen, Some("avatar-2250331")));
        assert!(!will_do(&seen, Some("avatar-new")) && !will_do(&[], None));
    }

    #[test]
    fn remembers_the_profiles_in_order() {
        let found = parse_profiles(&format_profiles(&profiles(DUMP)));
        let seen: Vec<(&str, &str)> = found.iter().map(|p| (p.id.as_str(), p.name.as_str())).collect();
        assert_eq!(seen, [("avatar-d35883dc-6216", "Ann"), ("avatar-2250331", "Bo & Co")]);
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
