//! The TV's log (logcat), streamed while the UI's log view is open, and the
//! filters plugins offer onto it (NetTV's lines, say).
//!
//! One `adb logcat` runs for as long as the view is open ([`Stream`]): it
//! starts with the last [`BACKLOG`] lines, then only new ones come over the
//! network. A filter is applied as the view is drawn, so it's live.

use crate::tv::Tv;
use std::io::BufRead;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The lines of the TV's log a plugin picks out: from its packages'
/// processes, or with any of its words.
pub struct LogFilter {
    /// What the log view's tab says.
    pub name: &'static str,
    /// Packages whose processes' lines it keeps (their process ids looked
    /// up while the log streams).
    pub packages: &'static [&'static str],
    /// A line with any of these (any case) is kept too.
    pub words: &'static [&'static str],
    /// The listing action that lists these lines (`philips.nettv_log`): an
    /// interactive front end shows this filter's tab of its log instead,
    /// live.
    pub command: Option<&'static str>,
}

impl LogFilter {
    /// Whether it keeps `line` of `logcat -v time`, given the process ids
    /// of each package now (`pids`).
    pub fn keeps(&self, line: &str, pids: &[(String, Vec<String>)]) -> bool {
        let mine = || pids.iter().filter(|(p, _)| self.packages.contains(&p.as_str())).flat_map(|(_, ids)| ids);
        if let Some(pid) = log_pid(line)
            && mine().any(|id| id == pid)
        {
            return true;
        }
        let lower = line.to_lowercase();
        self.words.iter().any(|w| lower.contains(w))
    }
}

/// The process id of a `logcat -v time` line: `11-28 10:00:00.000 D/tag( 1234): ...`.
pub fn log_pid(line: &str) -> Option<&str> {
    let open = line.find('(')?;
    let close = open + line[open..].find("):")?;
    Some(line[open + 1..close].trim()).filter(|p| p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty())
}

/// The time of a `logcat -v time` line (`11-28 10:00:00.000`), which sorts
/// as text.
pub fn log_time(line: &str) -> Option<&str> {
    let t = line.get(..18)?;
    let b = t.as_bytes();
    (b[2] == b'-' && b[5] == b' ' && b[8] == b':' && b[14] == b'.').then_some(t)
}

static REGISTRY: crate::plugin::Registry<LogFilter> = crate::plugin::Registry::new();

/// Set the log filters of the enabled plugins.
pub fn install(filters: Vec<LogFilter>) {
    REGISTRY.install(filters);
}

/// Every log filter the enabled plugins offer (none before [`install`]).
pub fn all() -> &'static [LogFilter] {
    REGISTRY.get().unwrap_or_default()
}

/// How many lines a [`Tail`] keeps.
pub const KEEP: usize = 5000;

/// How many old lines the stream starts with.
pub const BACKLOG: usize = 1000;

/// A log's lines as read so far, numbered from the first ever kept (as
/// [`crate::log::recent_numbered`]), so a line keeps its number as more
/// come and the oldest go.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Tail {
    /// The number of `lines[0]`.
    pub first: usize,
    pub lines: Vec<String>,
}

impl Tail {
    /// Add a line, the oldest going past [`KEEP`].
    pub fn push(&mut self, line: String) {
        self.lines.push(line);
        if self.lines.len() > KEEP {
            let over = self.lines.len() - KEEP;
            self.lines.drain(..over);
            self.first += over;
        }
    }
}

/// What the stream has so far, and how it's going.
#[derive(Debug, Default)]
pub struct StreamState {
    pub tail: Tail,
    /// The process ids of the filters' packages, as last looked up.
    pub pids: Vec<(String, Vec<String>)>,
    /// logcat is running.
    pub connected: bool,
    /// Why it isn't (it's tried again).
    pub error: Option<String>,
}

/// The TV's logcat, streamed into a [`Tail`] on threads of its own until
/// dropped. When the connection drops it starts again from the last line's
/// time, so nothing is missed or repeated.
pub struct Stream {
    pub state: Arc<Mutex<StreamState>>,
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<std::process::Child>>>,
}

/// How long to wait before starting logcat again.
const AGAIN: Duration = Duration::from_secs(2);
/// How often the filters' process ids are looked up again.
const PIDS_EVERY: Duration = Duration::from_secs(10);

impl Stream {
    /// Stream `tv`'s logcat, looking up the process ids of `packages`.
    pub fn start(tv: Tv, packages: Vec<&'static str>) -> Stream {
        Stream::resume(tv, packages, Arc::default())
    }

    /// [`Stream::start`], adding to the lines `state` has (a stream stopped
    /// earlier): from the last of them, so what came in between is read too.
    pub fn resume(tv: Tv, packages: Vec<&'static str>, state: Arc<Mutex<StreamState>>) -> Stream {
        let s = Stream { state, stop: Arc::default(), child: Arc::default() };
        let (state, stop, child) = (s.state.clone(), s.stop.clone(), s.child.clone());
        let tv2 = Tv { ip: tv.ip.clone() };
        let _ = std::thread::Builder::new().name("logcat".into()).spawn(move || read_logcat(&tv, &state, &stop, &child));
        if !packages.is_empty() {
            let (state, stop) = (s.state.clone(), s.stop.clone());
            let _ = std::thread::Builder::new().name("logcat-pids".into()).spawn(move || look_up_pids(&tv2, &packages, &state, &stop));
        }
        s
    }

    /// A stream of `lines` (and `pids`), nothing read from a TV: for tests.
    pub fn of(lines: Vec<String>, pids: Vec<(String, Vec<String>)>) -> Stream {
        let s = Stream::idle();
        {
            let mut st = s.state.lock().unwrap_or_else(PoisonError::into_inner);
            lines.into_iter().for_each(|l| st.tail.push(l));
            st.pids = pids;
            st.connected = true;
        }
        s
    }

    fn idle() -> Stream {
        Stream { state: Arc::default(), stop: Arc::default(), child: Arc::default() }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(mut c) = self.child.lock().unwrap_or_else(PoisonError::into_inner).take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn lock(state: &Mutex<StreamState>) -> std::sync::MutexGuard<'_, StreamState> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Sleep `d`, waking early when stopped.
fn rest(d: Duration, stop: &AtomicBool) {
    let since = Instant::now();
    while since.elapsed() < d && !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn read_logcat(tv: &Tv, state: &Mutex<StreamState>, stop: &AtomicBool, child: &Mutex<Option<std::process::Child>>) {
    // the last line had, to start again after (none: the backlog)
    let mut last: Option<String> = lock(state).tail.lines.iter().rev().find(|l| log_time(l).is_some()).cloned();
    while !stop.load(Ordering::Relaxed) {
        let since = last.as_deref().and_then(log_time).map_or_else(|| BACKLOG.to_string(), str::to_string);
        match tv.stream_adb(&["logcat", "-v", "time", "-T", &since]) {
            Ok(mut c) => {
                let out = c.stdout.take();
                *child.lock().unwrap_or_else(PoisonError::into_inner) = Some(c);
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                lock(state).connected = true;
                lock(state).error = None;
                crate::tlog!("logcat: streaming from {since}");
                // starting again: lines up to the last one had are repeats
                let mut catchup = Catchup { had: last.clone() };
                for line in out.into_iter().flat_map(|o| std::io::BufReader::new(o).lines()) {
                    let Ok(line) = line else { break };
                    let line = line.trim_end_matches('\r').to_string();
                    if !catchup.is_new(&line) {
                        continue;
                    }
                    // only a line with a time says where to start again
                    if log_time(&line).is_some() {
                        last = Some(line.clone());
                    }
                    lock(state).tail.push(line);
                }
                let mut st = lock(state);
                st.connected = false;
                if !stop.load(Ordering::Relaxed) {
                    st.error = Some("the connection dropped".into());
                    crate::tlog!("logcat: the stream ended; starting it again");
                }
            }
            Err(e) => {
                crate::tlog!("logcat: {e}");
                let mut st = lock(state);
                st.connected = false;
                st.error = Some(e.to_string());
            }
        }
        if let Some(mut c) = child.lock().unwrap_or_else(PoisonError::into_inner).take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        rest(AGAIN, stop);
    }
}

/// Starting logcat again from the last line's time: what it sends that was
/// had already (that line, those before it, its `beginning of` markers).
struct Catchup {
    had: Option<String>,
}

impl Catchup {
    /// Whether `line` is new.
    fn is_new(&mut self, line: &str) -> bool {
        let Some(had) = &self.had else { return true };
        if line == had {
            self.had = None;
            return false;
        }
        match log_time(line) {
            // a marker (--------- beginning of main): sent again on starting
            None => false,
            Some(t) if Some(t) <= log_time(had) => false,
            Some(_) => {
                self.had = None;
                true
            }
        }
    }
}

fn look_up_pids(tv: &Tv, packages: &[&'static str], state: &Mutex<StreamState>, stop: &AtomicBool) {
    while !stop.load(Ordering::Relaxed) {
        let pids: Vec<(String, Vec<String>)> =
            packages.iter().map(|p| (p.to_string(), tv.shell(&["pidof", p]).unwrap_or_default().split_whitespace().map(str::to_string).collect())).collect();
        lock(state).pids = pids;
        rest(PIDS_EVERY, stop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NETTV: LogFilter = LogFilter { name: "NetTV", packages: &["org.droidtv.nettvbrowser"], words: &["chromium", "console"], command: None };

    #[test]
    fn filters_keep_their_processes_and_words() {
        let pids = vec![("org.droidtv.nettvbrowser".to_string(), vec!["1234".to_string()])];
        assert!(NETTV.keeps("11-28 10:00:00.000 D/Browser( 1234): page loaded", &pids));
        assert!(NETTV.keeps("11-28 10:00:00.000 I/chromium(  999): [INFO:CONSOLE] hi", &pids));
        assert!(!NETTV.keeps("11-28 10:00:00.000 D/Audio(  999): volume 12", &pids));
        // not running: only the words
        assert!(!NETTV.keeps("11-28 10:00:00.000 D/Browser( 1234): page loaded", &[]));
    }

    #[test]
    fn lines_read() {
        assert_eq!(log_pid("11-28 10:00:00.000 D/tag( 1234): x"), Some("1234"));
        assert_eq!(log_pid("--------- beginning of main"), None);
        assert_eq!(log_time("11-28 10:00:00.000 D/tag( 1234): x"), Some("11-28 10:00:00.000"));
        assert_eq!(log_time("--------- beginning of main"), None);
        assert!(log_time("11-28 10:00:00.000 x") < log_time("11-28 10:00:01.000 x"));
    }

    #[test]
    fn starting_again_repeats_nothing() {
        // logcat -T '<time of the last line had>' sends a marker, the lines of
        // that time (the last had among them), then what's new
        let mut c = Catchup { had: Some("11-30 10:00:01.000 D/b(  1): two".into()) };
        let sent = [
            "--------- beginning of main",
            "11-30 10:00:01.000 D/a(  1): one",
            "11-30 10:00:01.000 D/b(  1): two",
            "11-30 10:00:01.000 D/c(  1): three, the same time, new",
            "--------- beginning of system",
            "11-30 10:00:02.000 D/d(  1): four",
        ];
        let new: Vec<&str> = sent.into_iter().filter(|l| c.is_new(l)).collect();
        assert_eq!(new, sent[3..].to_vec());
        // the last had not sent again (gone): what's later than it is new
        let mut c = Catchup { had: Some("11-30 10:00:01.000 D/b(  1): two".into()) };
        assert!(!c.is_new("11-30 10:00:00.900 D/a(  1): older"));
        assert!(c.is_new("11-30 10:00:01.200 D/e(  1): later"));
        // the first start: everything
        assert!(Catchup { had: None }.is_new("--------- beginning of main"));
    }

    #[test]
    fn the_oldest_go_and_numbers_stay() {
        let mut t = Tail::default();
        (0..KEEP + 3).for_each(|i| t.push(i.to_string()));
        assert_eq!(t.lines.len(), KEEP);
        assert_eq!(t.first, 3);
        assert_eq!(t.lines[0], "3");
    }
}
