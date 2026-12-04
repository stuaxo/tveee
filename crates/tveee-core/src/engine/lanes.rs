//! The worker lanes: actions are routed to keys, act, read or idle lanes,
//! and the refresh reads the TV's state; they share [`Shared`].

use super::*;
use crate::readings::{Power, Window};

/// A thread with a name (shown in the debug log, `TVEEE_LOG`).
pub fn spawn_named(name: &str, f: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name(name.to_string()).spawn(f);
}

/// Which lane an action goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lane {
    /// Remote keys and typing ([`send_keys`]).
    Keys,
    /// Things the user did that change the TV ([`Actor`]), one at a time.
    Act,
    /// Things the user is waiting to see (the guide, what's running).
    Read,
    /// Work nobody is waiting for, done when the user pauses ([`background`]).
    Idle,
}

pub fn lane(a: &Action) -> Lane {
    match a {
        Action::Key(_) | Action::Text(_) => Lane::Keys,
        Action::LoadGuide
        | Action::LoadList
        | Action::Listing { .. }
        | Action::CheckRunning
        | Action::WatchPanel(..)
        | Action::PreviewPanel(_)
        | Action::WatchSystem(_)
        | Action::WatchList(_) => Lane::Read,
        Action::PrefetchInfo | Action::ListAhead(_) => Lane::Idle,
        _ => Lane::Act,
    }
}

/// Hand each action to its lane, noting when the user last asked for
/// something. Ends when the UI hangs up.
pub fn route(actions: &Receiver<Action>, shared: &Shared, lanes: &[(Lane, Sender<Action>)]) {
    for a in actions {
        // not work for anyone: what the refresh should read. Opened, it's
        // read now (the user is looking), not at the next refresh
        if let Some(opened) = watch(&a, shared) {
            if let Some((_, to)) = lanes.iter().find(|(x, _)| *x == Lane::Act).filter(|_| opened) {
                let _ = to.send(Action::Wake);
            }
            continue;
        }
        let l = lane(&a);
        if l != Lane::Idle {
            shared.touched();
        }
        let Some((_, to)) = lanes.iter().find(|(x, _)| *x == l) else { continue };
        if to.send(a).is_err() {
            return;
        }
    }
}

/// What the refresh should read, set: for the actions that say so (a panel,
/// the preview, the system figures, the list opened or closed), whether
/// it was opened; None for any other action.
fn watch(a: &Action, shared: &Shared) -> Option<bool> {
    match a {
        Action::WatchPanel(id, on) => {
            let mut open = lock(&shared.panels);
            if *on {
                open.insert(id);
            } else {
                open.remove(id);
            }
            Some(*on)
        }
        Action::PreviewPanel(on) => {
            shared.preview.store(*on, Ordering::Relaxed);
            Some(*on)
        }
        Action::WatchSystem(on) => {
            shared.system_watch.store(*on, Ordering::Relaxed);
            Some(*on)
        }
        Action::WatchList(on) => {
            shared.list_watch.store(*on, Ordering::Relaxed);
            Some(*on)
        }
        _ => None,
    }
}

/// Send remote keys and typing as they come, over a shell kept open on the
/// TV, written raw to an input device where possible (see `crate::keys`).
pub fn send_keys(tv: Tv, keys: &Receiver<Action>, tx: &Sender<Msg>) {
    let mut session = crate::keys::Session::new(tv);
    session.warm();
    while let Ok(first) = keys.recv() {
        let mut queued = vec![first];
        queued.extend(keys.try_iter());
        for batch in batches(coalesce(queued)) {
            let result = match batch {
                Batch::Keys(codes) => {
                    let presses: Vec<(u32, bool)> = codes.iter().map(|c| (*c, false)).collect();
                    session.press(&presses).map(|()| codes.iter().map(|c| key_name(*c)).collect::<Vec<_>>().join(" "))
                }
                Batch::One(Action::Text(t)) => session.text(&t).map(|()| format!("typed \"{t}\"")),
                Batch::One(_) => continue,
            };
            let msg = match result {
                Ok(note) => Msg::Note(note),
                Err(e) => Msg::Failed(e.to_string()),
            };
            if tx.send(msg).is_err() {
                return;
            }
        }
    }
}

/// Fold queued actions: consecutive seeks/volume steps add up, so holding a
/// key doesn't leave a backlog of round trips.
pub fn coalesce(actions: Vec<Action>) -> Vec<Action> {
    let mut out: Vec<Action> = Vec::new();
    for a in actions {
        match (out.last_mut(), &a) {
            (Some(Action::Seek(x)), Action::Seek(y)) => *x += y,
            (Some(Action::Volume(x)), Action::Volume(y)) => *x += y,
            (Some(Action::Refresh), Action::Refresh) => {}
            // typing quickly: one round trip
            (Some(Action::Text(x)), Action::Text(y)) => x.push_str(y),
            _ => out.push(a),
        }
    }
    out
}

#[derive(Debug, PartialEq)]
pub enum Batch {
    Keys(Vec<u32>),
    One(Action),
}

/// Group runs of remote keys so typing ↓↓↓⏎ quickly is one round trip, in order.
pub fn batches(actions: Vec<Action>) -> Vec<Batch> {
    let mut out: Vec<Batch> = Vec::new();
    for a in actions {
        match (out.last_mut(), a) {
            (Some(Batch::Keys(ks)), Action::Key(k)) => ks.push(k),
            (_, Action::Key(k)) => out.push(Batch::Keys(vec![k])),
            (_, a) => out.push(Batch::One(a)),
        }
    }
    out
}

/// What the lanes share.
pub struct Shared {
    pub ip: String,
    /// Set by the UI on quit: finish up, and don't open new port forwards.
    pub stop: Arc<AtomicBool>,
    /// The app in front, as of the last refresh.
    pub pkg: std::sync::Mutex<Option<String>>,
    /// Kinds of apps tveee has no entry for (fetched in the background).
    pub guesses: std::sync::Mutex<Vec<apps::Guess>>,
    /// Apps with a proper search (fetched in the background, or when needed).
    pub searchable: std::sync::Mutex<Vec<search::Searchable>>,
    /// Actions running now: the refresh holds off for them.
    pub busy: std::sync::atomic::AtomicUsize,
    /// When the user last asked for something: background work waits for a lull.
    pub input_at: std::sync::Mutex<Instant>,
    /// Something the user did may have changed live TV's channel.
    pub channel_stale: AtomicBool,
    /// The first refresh has been shown (background work waits for it).
    pub shown: AtomicBool,
    /// The panels open: the refresh reads them too.
    pub panels: std::sync::Mutex<std::collections::BTreeSet<&'static str>>,
    /// The preview panel is open: its lane makes pictures.
    pub preview: AtomicBool,
    /// The system panel is open: the refresh reads the system figures.
    pub system_watch: AtomicBool,
    /// The list pane is open: the refresh reads where the list is.
    pub list_watch: AtomicBool,
    /// A picture of what an app's player is playing, for the preview.
    pub art: std::sync::Mutex<Option<ArtNow>>,

    /// The launcher's apps have been sent (held while they're being read, so
    /// they're read once, by whichever lane gets there first).
    pub apps_sent: std::sync::Mutex<bool>,
    /// Lists read ahead of being opened (and read lately), by their link:
    /// opening one is then at once ([`Ahead`]).
    pub ahead: std::sync::Mutex<Ahead>,
}

/// How long a list read (ahead, or opened) answers for itself.
pub const AHEAD_KEEP: Duration = Duration::from_secs(60);
/// How many lists are kept.
const AHEAD_MAX: usize = 32;

/// Lists read lately, by their link (see [`Shared::ahead`]).
#[derive(Default)]
pub struct Ahead {
    lists: std::collections::HashMap<String, (Instant, crate::provider::ContextList)>,
}

impl Ahead {
    /// List `at`, if it was read in the last [`AHEAD_KEEP`].
    pub fn get(&self, at: &str) -> Option<crate::provider::ContextList> {
        self.lists.get(at).filter(|(t, _)| t.elapsed() < AHEAD_KEEP).map(|(_, l)| l.clone())
    }

    /// Keep `l` as list `at`, the oldest going when there are too many.
    pub fn put(&mut self, at: &str, l: crate::provider::ContextList) {
        self.lists.retain(|_, (t, _)| t.elapsed() < AHEAD_KEEP);
        if self.lists.len() >= AHEAD_MAX
            && let Some(oldest) = self.lists.iter().min_by_key(|(_, (t, _))| *t).map(|(k, _)| k.clone())
        {
            self.lists.remove(&oldest);
        }
        self.lists.insert(at.to_string(), (Instant::now(), l));
    }

    /// Whether `at` is kept and fresh.
    pub fn has(&self, at: &str) -> bool {
        self.lists.get(at).is_some_and(|(t, _)| t.elapsed() < AHEAD_KEEP)
    }
}

/// How long the user has to leave things alone before background work runs.
pub const LULL: Duration = Duration::from_secs(2);
/// How long the refresh holds off for an action before going ahead anyway.
pub const HOLD_OFF: Duration = Duration::from_millis(1500);
/// How often live TV's channel is read again when nothing suggests it changed.
pub const CHANNEL_EVERY: Duration = Duration::from_secs(5);

pub fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Shared {
    pub fn new(ip: String, stop: Arc<AtomicBool>) -> Shared {
        Shared {
            ip,
            stop,
            pkg: Default::default(),
            guesses: Default::default(),
            searchable: Default::default(),
            busy: Default::default(),
            input_at: std::sync::Mutex::new(Instant::now()),
            channel_stale: AtomicBool::new(true),
            shown: AtomicBool::new(false),
            panels: Default::default(),
            preview: AtomicBool::new(false),
            system_watch: AtomicBool::new(false),
            list_watch: AtomicBool::new(false),
            art: Default::default(),

            apps_sent: std::sync::Mutex::new(false),
            ahead: Default::default(),
        }
    }

    pub fn tv(&self) -> Tv {
        Tv { ip: self.ip.clone() }
    }

    pub fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// The user asked for something.
    pub fn touched(&self) {
        *lock(&self.input_at) = Instant::now();
        self.channel_stale.store(true, Ordering::Relaxed);
    }

    /// Nothing asked for lately and nothing running: background work may go.
    pub fn idle(&self) -> bool {
        self.shown.load(Ordering::Relaxed) && self.busy.load(Ordering::Relaxed) == 0 && lock(&self.input_at).elapsed() >= LULL
    }

    /// Wait for a lull; false if quitting meanwhile.
    pub fn wait_idle(&self) -> bool {
        while !self.idle() {
            if self.stopping() {
                return false;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        !self.stopping()
    }
}

/// Read the launcher's apps and send them, unless that's been done. False if
/// the TV couldn't say (try again later).
pub fn send_apps(shared: &Shared, tv: &Tv, tx: &Sender<Msg>) -> bool {
    let mut sent = lock(&shared.apps_sent);
    if *sent {
        return true;
    }
    let Some(rows) = app_rows(shared, tv) else { return false };
    let _ = tx.send(Msg::Apps(rows));
    *sent = true;
    true
}

/// The launcher's rows, read from the TV now.
pub fn app_rows(shared: &Shared, tv: &Tv) -> Option<Vec<Entry>> {
    let pm = tv.shell(&["cmd", "package", "list", "packages"]).ok()?;
    let guesses = apps::guesses(tv);
    *lock(&shared.guesses) = guesses.clone();
    let default_home = apps::default_home(tv).ok().flatten();
    let default_pkg = default_home.as_deref().map(|c| c.split('/').next().unwrap_or(c));
    Some(launcher_entries(&apps::installed_aliases(&pm), &guesses, default_pkg))
}

/// Tell the ui which apps are running.
pub fn send_running(tv: &Tv, tx: &Sender<Msg>) {
    let cmd = format!("ps -A -o NAME; echo @@; {}", apps::PERSISTENT_CMD);
    if let Ok(out) = tv.shell(&[&cmd]) {
        let (ps, pers) = out.split_once("@@").unwrap_or((&out, ""));
        let mut running = apps::running(ps);
        // and what a running host shows (iPlayer, in the NetTV browser)
        let hosted: Vec<&str> = running.iter().filter_map(|p| apps::hosted(tv, p)).collect();
        running.extend(hosted.into_iter().map(str::to_string));
        let _ = tx.send(Msg::Running(running, apps::persistent(pers)));
    }
}

/// The refresh lane: what's on, every [`REFRESH`], or sooner when woken
/// (after an action). Holds off while an action runs.
/// An app's name and kind, if known.
type Who = Option<(String, apps::Kind)>;

/// How often the refresh asks again which NetTV app is showing.
const NAMED_EVERY: Duration = Duration::from_secs(30);

pub struct Refresher {
    pub tv: Tv,
    pub shared: Arc<Shared>,
    /// Live TV's channel, and when it was read.
    pub channel: Option<(crate::provider::Channel, Instant)>,
    /// The app's better name ([`nowplaying::named`]): for which package,
    /// when it was read, and the name.
    pub named: Option<(String, Instant, Who)>,
    /// The last whole power and window readings: a busy TV's dumpsys
    /// sometimes answers with nothing, which isn't standby or "nothing in
    /// front" (see [`crate::readings::Kept`]).
    pub kept_power: crate::readings::Kept<crate::readings::Power>,
    pub kept_window: crate::readings::Kept<crate::readings::Window>,
    /// What the last refresh said was on: a title the media session drops
    /// for a moment is kept while the same thing plays.
    pub last_activity: Option<Activity>,
    /// The prefetch lane ([`prefetch_lane`]): what's playing read ahead.
    pub prefetch: Sender<String>,
    /// The link last asked to be read ahead (each once).
    pub prefetched: Option<String>,
    /// The state last shown, as [`state_line`] says it: a change is logged.
    pub said: String,
    /// The system figures last read, and when (read less often, or not at
    /// all, when they aren't shown: see [`system_wanted`]).
    pub system: Option<(info::System, Instant)>,
    /// When the last refresh read the TV (for when playback should end).
    pub read_at: Instant,
}

/// Whether the system figures need reading now: they're shown (the top
/// line's load and memory, or the system panel), and in low-bandwidth mode
/// not read for a while.
pub fn system_wanted(shown: bool, low: bool, last_read: Option<Duration>) -> bool {
    shown && last_read.is_none_or(|ago| !low || ago >= super::SYSTEM_LOW)
}

/// For how long after the user does something the refresh keeps its
/// one-second pace even with low bandwidth on: what they did takes a moment
/// to finish on the TV, and they're watching for it.
pub const BUSY_FOR: Duration = Duration::from_secs(5);

/// How long the refresh waits for its next read: a second; with low
/// bandwidth on, four (a second for a while after the user did something:
/// `since_input`), or just after what's playing should end if that's
/// sooner (so the end shows on time). `left`: how long it has to go.
pub fn next_wait(low: bool, left: Option<Duration>, since_input: Duration) -> Duration {
    if !low || since_input < BUSY_FOR {
        return REFRESH;
    }
    match left {
        Some(l) => (l + Duration::from_millis(500)).clamp(REFRESH, super::REFRESH_LOW),
        None => super::REFRESH_LOW,
    }
}

/// How long `a` has to go, `ago` after it was read: playing (not paused)
/// with a length.
pub fn time_left(a: Option<&Activity>, ago: Duration) -> Option<Duration> {
    let p = a?.progress.as_ref().filter(|p| !p.paused)?;
    let left = p.duration? - p.position - ago.as_secs_f64();
    Some(Duration::from_secs_f64(left.max(0.0)))
}

/// What a refresh shows, in one line for the log: the what line, the
/// title, the app in front, and whether there's a position. The position
/// itself is left out (it moves every refresh).
pub fn state_line(s: &Snapshot) -> String {
    let a = s.activity.as_ref();
    let position = match (s.exact, a.is_some_and(|a| a.progress.is_some())) {
        (true, _) => "exact position",
        (false, true) => "position",
        (false, false) => "no position",
    };
    format!(
        "{} | {} | {} | {position}",
        a.map_or("(nothing)", |a| a.what.as_str()),
        a.and_then(|a| a.title.as_deref()).unwrap_or("-"),
        s.focus.as_deref().unwrap_or("-"),
    )
}

impl Refresher {
    pub fn run(mut self, wake: &Receiver<()>, tx: Sender<Msg>) {
        // every REFRESH, or when woken; until the action lane has gone
        loop {
            let low = crate::options::get(crate::options::LOW_BANDWIDTH);
            let since_input = lock(&self.shared.input_at).elapsed();
            let wait = next_wait(low, time_left(self.last_activity.as_ref(), self.read_at.elapsed()), since_input);
            if let Err(RecvTimeoutError::Disconnected) = wake.recv_timeout(wait) {
                break;
            }
            // several wake-ups at once: one refresh
            while wake.try_recv().is_ok() {}
            let held = Instant::now();
            while self.shared.busy.load(Ordering::Relaxed) > 0 && held.elapsed() < HOLD_OFF && !self.shared.stopping() {
                std::thread::sleep(Duration::from_millis(20));
            }
            if self.shared.stopping() {
                break;
            }
            let started = Instant::now();
            self.read_at = started;
            let msg = match self.snapshot() {
                Ok(s) => {
                    let now = state_line(&s);
                    if now != self.said {
                        crate::tlog!("state: {now}  (was: {}; read in {}ms)", self.said, started.elapsed().as_millis());
                        self.said = now;
                    }
                    Msg::Snap(Box::new(s), Instant::now())
                }
                // e.g. while it reboots; keep trying every second
                Err(e) => {
                    crate::tlog!("refresh FAILED: {e}");
                    Msg::Failed(format!("waiting for the TV ({e})"))
                }
            };
            if tx.send(msg).is_err() {
                break;
            }
            self.shared.shown.store(true, Ordering::Relaxed);
        }
        // the port forward goes before the message channel, so the UI can wait for it
        drop(self);
        drop(tx);
    }

    /// Live TV in `pkg`: its channel is read again only now and then, or
    /// when the user may have changed it.
    pub fn live(&mut self, pkg: &str) -> Option<Activity> {
        let stale = self.shared.channel_stale.swap(false, Ordering::Relaxed);
        if stale || self.channel.as_ref().is_none_or(|(_, at)| at.elapsed() >= CHANNEL_EVERY) {
            self.channel = nowplaying::live_channel(&self.tv, pkg).map(|c| (c, Instant::now()));
        }
        let (ch, _) = self.channel.as_ref()?;
        nowplaying::live_on(&self.tv, pkg, ch)
    }

    /// [`nowplaying::named`], read again every [`NAMED_EVERY`] (it costs an adb call).
    fn named(&mut self, pkg: &str, who: Who) -> Who {
        if !nowplaying::has_namer(pkg) {
            return who;
        }
        match &self.named {
            Some((p, at, name)) if p == pkg && at.elapsed() < NAMED_EVERY => name.clone(),
            _ => {
                let name = nowplaying::named(&self.tv, pkg, who);
                self.named = Some((pkg.to_string(), Instant::now(), name.clone()));
                name
            }
        }
    }

    pub fn snapshot(&mut self) -> Result<Snapshot> {
        let tv = &self.tv;
        let open: Vec<&'static crate::panel::Spec> = lock(&self.shared.panels).iter().filter_map(|id| crate::panel::by_id(id)).collect();
        let shown = crate::options::get(crate::options::SHOW_LOAD) || self.shared.system_watch.load(Ordering::Relaxed);
        let low = crate::options::get(crate::options::LOW_BANDWIDTH);
        let want_system = system_wanted(shown, low, self.system.as_ref().map(|(_, at)| at.elapsed()));
        let (power, window, media_dump, audio, system, panels) = std::thread::scope(|sc| {
            let l = sc.spawn(move || open.iter().map(|p| (p.id, (p.read)(tv))).collect::<Vec<_>>());
            let p = sc.spawn(|| tv.read_whole::<Power>());
            let w = sc.spawn(|| tv.read_whole::<Window>());
            let m = sc.spawn(|| tv.media_text());
            // the system figures: only while shown (and less often with low bandwidth)
            let y = sc.spawn(|| if want_system { info::read_system(tv).map(Some) } else { Ok(None) });
            let a = tv.audio_text();
            let j = |h: std::thread::ScopedJoinHandle<'_, Result<String>>| h.join().unwrap_or_else(|_| Ok(String::new()));
            let y = y.join().ok().and_then(std::result::Result::ok).flatten();
            let p = p.join().unwrap_or(Ok(None));
            let w = w.join().unwrap_or(Ok(None));
            (p, w, j(m), a, y, l.join().unwrap_or_default())
        });
        // fresh figures, else the last ones while they're still shown
        let system = match system {
            Some(s) => {
                self.system = Some((s.clone(), Instant::now()));
                s
            }
            None if shown => self.system.as_ref().map(|(s, _)| s.clone()).unwrap_or_default(),
            None => {
                self.system = None;
                info::System::default()
            }
        };
        // not a whole answer (asked twice): the last whole one
        let (power, window, audio) = (self.kept_power.settle(power)?, self.kept_window.settle(window)?, audio?);
        let media_dump = media_dump.unwrap_or_else(|e| {
            crate::tlog!("refresh: no media sessions read ({e}); taken as none");
            String::new()
        });
        let awake = power.awake();
        let pkg = window.package();
        *lock(&self.shared.pkg) = pkg.clone();
        let sessions = media::parse_media_sessions(&media_dump);
        let sessions = match &pkg {
            Some(p) => media::with_audio_players(sessions, p, window.uid(p), &media::parse_audio_players(&audio)),
            None => sessions,
        };
        let guesses = lock(&self.shared.guesses).clone();
        let mut exact = false;
        // live TV: the channel and programme (when the TV can say)
        let mut live = match (&pkg, awake) {
            (Some(p), true) if live_provider().is_some_and(|lp| lp.hosts().contains(&p.as_str())) => self.live(p),
            _ => None,
        };
        let activity = match (&pkg, awake) {
            (_, false) => Some(Activity::just("In standby")),
            (Some(_), true) if live.is_some() => live.take(),
            (Some(pkg), true) => nowplaying::activity_with(pkg, self.named(pkg, apps::identify(pkg, &guesses)), &sessions),
            (None, true) => None,
        };
        // an app with its own player (YouTube, Kodi): exact position, the
        // show, stream details, a link, and a picture for the preview
        let mut art = None;
        let activity = match (pkg.as_deref(), awake) {
            (Some(p), true) => match crate::provider::for_package(p).and_then(|pr| pr.player()) {
                Some(player) => {
                    let (a, playing) = nowplaying::with_player(&self.tv, p, player, activity, &sessions);
                    exact = a.as_ref().is_some_and(|a| a.progress.is_some());
                    art = playing.and_then(|pl| {
                        let progress = pl.progress;
                        Some(ArtNow {
                            pkg: p.to_string(),
                            art: pl.art?,
                            moves: pl.art_moves,
                            position: progress.map(|x| x.position),
                            paused: progress.is_none_or(|x| x.paused),
                            at: Instant::now(),
                        })
                    });
                    a
                }
                None => activity,
            },
            _ => activity,
        };
        // where the list is, while the ui shows it (one small read)
        let list_place = match (pkg.as_deref(), awake && self.shared.list_watch.load(Ordering::Relaxed)) {
            (Some(p), true) => {
                crate::provider::for_package(p).and_then(|pr| pr.player()).filter(|pl| pl.has_list()).and_then(|pl| pl.list_place(&self.tv).handled().flatten())
            }
            _ => None,
        };
        let asking =
            pkg.as_deref().filter(|_| awake).and_then(crate::provider::for_package).and_then(|pr| pr.player()).and_then(crate::provider::Player::asking);
        let hosted = pkg.as_deref().filter(|_| awake).and_then(|p| {
            let (_, _, who) = self.named.as_ref().filter(|(n, ..)| n == p)?;
            apps::hosted_by(p, &who.as_ref()?.0).map(str::to_string)
        });
        let activity = activity.map(|a| nowplaying::keep_title(self.last_activity.as_ref(), a));
        self.last_activity.clone_from(&activity);
        // something new playing whose details are slow to read (a YouTube
        // video): read them in a lull, so its list opens at once
        let link = activity.as_ref().and_then(|a| a.url.clone());
        let reads_ahead = pkg.as_deref().and_then(crate::provider::for_package).and_then(|pr| pr.details()).is_some_and(crate::provider::Details::read_ahead);
        if let Some(link) =
            link.filter(|l| wants_prefetch(self.prefetched.as_deref(), Some(l), reads_ahead, crate::options::get(crate::options::PREFETCH_YOUTUBE)))
        {
            let _ = self.prefetch.send(link.clone());
            self.prefetched = Some(link);
        }
        *lock(&self.shared.art) = art;
        Ok(Snapshot {
            activity,
            volume: media::parse_volume(&audio),
            muted: media::parse_muted(&audio),
            exact,
            standby: !awake,
            kind: pkg.as_deref().and_then(|p| {
                let known = apps::by_package(p).is_some();
                apps::identify(p, &guesses).map(|(_, k)| if known { k.as_str().to_string() } else { format!("{}, guessed", k.as_str()) })
            }),
            power: Some(power.wakefulness.clone()),
            focus: window.focus.clone(),
            system,
            panels,
            list_place,
            asking,
            hosted,
        })
    }
}

/// The action lane: what the user did, one at a time, as soon as it comes.
/// Each wakes the refresh when done, so the screen catches up.
pub struct Actor {
    pub tv: Tv,
    pub shared: Arc<Shared>,
    /// What `Action::Run` can run.
    pub actions: Vec<ActionDescriptor>,
    /// Wakes the refresh.
    pub wake: Sender<()>,
    /// The read lane (to update the running apps after launching, closing).
    pub reads: Sender<Action>,
    /// A pairing under way (its id, and how to finish): the TV is showing a PIN.
    pub pairing: Option<(&'static str, crate::pairing::Finish)>,
}

impl Actor {
    pub fn run(mut self, actions: &Receiver<Action>, tx: Sender<Msg>) {
        while let Ok(first) = actions.recv() {
            // keys already pressed still go, even when quitting
            let mut queued = vec![first];
            queued.extend(actions.try_iter());
            if self.shared.stopping() {
                queued.retain(|a| *a != Action::Refresh);
            }
            for a in coalesce(queued) {
                self.shared.busy.fetch_add(1, Ordering::Relaxed);
                let result = self.act(a, &tx);
                self.shared.busy.fetch_sub(1, Ordering::Relaxed);
                let _ = self.wake.send(());
                let msg = match result {
                    Ok(note) if note.is_empty() => continue,
                    Ok(note) => Msg::Note(note),
                    Err(e) => Msg::Failed(e.to_string()),
                };
                if tx.send(msg).is_err() {
                    return;
                }
            }
        }
        drop(self);
        drop(tx);
    }

    /// Seek exactly through the app's own player (YouTube, Kodi); None: it
    /// has none, or it can't now (then keys do it).
    pub fn exact_seek(&mut self, to: SeekTo) -> Option<f64> {
        let pkg = lock(&self.shared.pkg).clone()?;
        crate::provider::for_package(&pkg)?.player()?.seek(&self.tv, to).handled()
    }

    /// Carry out one action; returns status-line feedback.
    pub fn act(&mut self, a: Action, tx: &Sender<Msg>) -> Result<String> {
        // on already: starting it again could lose its place
        if let Action::Launch(target) | Action::Front(target) = &a
            && let Some(note) = apps::already_on(&self.tv, target)
        {
            let _ = tx.send(Msg::Unchanged(note));
            return Ok(String::new());
        }
        Ok(match a {
            Action::Favourite(ch, on) => {
                let Some(p) = live_provider() else { return Err(crate::error::Error::Failed("no live TV here".into())) };
                let done = crate::favourites::set(p, &crate::provider::Cx { tv: &self.tv }, ch.id, on);
                // the guide as synced (a failure puts the star back)
                let mut g = load_guide(&self.tv).map_err(|e| e.to_string());
                if let Ok(g) = &mut g {
                    g.news = None;
                }
                let _ = tx.send(Msg::Guide(g));
                crate::builtin::guide::fav_message(&ch, on, &done?)
            }
            Action::Watch(ch) => {
                let Some(p) = live_provider() else { return Err(crate::error::Error::Failed("no live TV here".into())) };
                let said = p.channels().expect("checked").tune(&crate::provider::Cx { tv: &self.tv }, &ch)?;
                self.shared.channel_stale.store(true, Ordering::Relaxed);
                said
            }
            Action::PlayPause => {
                let pkg = lock(&self.shared.pkg).clone();
                let player = pkg.as_deref().and_then(crate::provider::for_package).and_then(|p| p.player());
                // through the app's own player API when it has one, else the key
                if player.and_then(|p| p.play_pause(&self.tv).handled()).is_none() {
                    self.tv.keyevent(85)?;
                }
                "play/pause".into()
            }
            Action::Volume(0) => "volume".into(),
            Action::Volume(n) => {
                let key = if n > 0 { 24 } else { 25 };
                self.tv.keys(&vec![key; n.unsigned_abs() as usize])?;
                format!("volume {}{}", if n > 0 { "+" } else { "" }, n)
            }
            Action::Mute => {
                let now = media::is_muted(&self.tv)?.unwrap_or(false);
                let after = media::set_mute(&self.tv, !now)?;
                media::mute_said(!now, after)?.text
            }
            Action::MuteKnown(now) => {
                self.tv.keyevent(164)?;
                if now { "unmuted".into() } else { "muted".into() }
            }
            Action::Seek(d) => match self.exact_seek(SeekTo::By(d)) {
                Some(pos) => {
                    let _ = tx.send(Msg::Seeked(pos, Instant::now()));
                    format!("seeked {:+}s to {}", d, clock(pos))
                }
                None => {
                    // no video we can reach: fast-forward/rewind key presses
                    let n = media::presses(d.abs(), KEY_STEP).max(1);
                    let key = if d > 0.0 { 90 } else { 89 };
                    self.tv.keys(&vec![key; n as usize])?;
                    format!("skipped ~{:+}s ({n} key presses)", d.signum() * n as f64 * KEY_STEP)
                }
            },
            Action::Jump(f) => match self.exact_seek(SeekTo::Fraction(f)) {
                Some(pos) => {
                    let _ = tx.send(Msg::Seeked(pos, Instant::now()));
                    format!("jumped to {}%: {}", (f * 100.0).round(), clock(pos))
                }
                None => "jumping needs a video tveee can read (currently YouTube)".into(),
            },
            // the enabled plugins' actions as installed now (a plugin turned
            // on or off since the start), else the ones it started with
            Action::Run { id, args } => match crate::actions::find(crate::actions::installed().unwrap_or(&self.actions), id) {
                Some(a) if args.is_empty() && matches!(a.params, Params::Text { .. }) => "that needs some text".into(),
                // one line, for a status line
                Some(a) => a.run(&self.tv, &args)?.text.replace('\n', "; "),
                None => format!("no action '{id}' here"),
            },
            Action::Launch(target) => {
                apps::start(&self.tv, &target)?;
                let _ = self.reads.send(Action::CheckRunning);
                format!("launched {}", app_name(apps::pkg_of(&target)))
            }
            Action::Front(target) => {
                apps::bring_to_front(&self.tv, &target)?;
                format!("brought {} to the front", app_name(apps::pkg_of(&target)))
            }
            Action::Close(pkg) => {
                // an app shown by another closes with its host
                let front = lock(&self.shared.pkg).clone();
                if let Some(host) = front.filter(|f| apps::hosted(&self.tv, f) == Some(pkg.as_str())) {
                    self.tv.shell(&["am", "force-stop", &host])?;
                }
                self.tv.shell(&["am", "force-stop", &pkg])?;
                let _ = self.reads.send(Action::CheckRunning);
                format!("closed {}", app_name(&pkg))
            }
            Action::Restart { pkg, target } => {
                // back where it was, for apps whose session tveee can save
                let said = apps::restart(&self.tv, &pkg, &target, true)?;
                let _ = self.reads.send(Action::CheckRunning);
                said
            }
            Action::Search { pkg, query, keys: true } => search::keys_search(&self.tv, &pkg, &query, false)?,
            Action::Search { pkg, query, keys: false } => {
                let mut found = lock(&self.shared.searchable).clone();
                if found.is_empty() {
                    found = search::searchable(&self.tv)?;
                    *lock(&self.shared.searchable) = found.clone();
                }
                search::search_package(&self.tv, &found, &pkg, &query, false, false)?
            }
            Action::LoadInfo(ch, start) => {
                // the first read takes the TV a while: a thread of its own
                let (tv, tx) = (self.shared.tv(), tx.clone());
                std::thread::spawn(move || {
                    let info = live_provider()
                        .and_then(|p| p.guide())
                        .map_or(Ok(None), |g| g.info(&crate::provider::Cx { tv: &tv }, ch, start))
                        .map_err(|e| e.to_string());
                    let _ = tx.send(Msg::Info((ch, start), info));
                });
                String::new()
            }
            Action::Visualiser => crate::builtin::media::visualiser_of(&self.tv, None)?,
            Action::ListGo(to) => {
                let pkg = lock(&self.shared.pkg).clone().unwrap_or_default();
                let player = crate::provider::for_package(&pkg).and_then(|p| p.player());
                let place = || player.filter(|p| p.has_list()).and_then(|p| p.list_place(&self.tv).handled().flatten()).map(|p| p.key);
                let before = place();
                let said = match player.map(|p| p.go(&self.tv, &to).or_fallback()) {
                    Some(Ok(Some(said))) => said,
                    Some(Err(e)) => return Err(e),
                    _ => crate::builtin::info::go(&self.tv, &pkg, &to)?,
                };
                // it changed what the app shows: its list, read as soon as the
                // app shows another (a folder takes it a moment), not left for
                // the refresh to notice (4s with low bandwidth)
                let until = Instant::now() + Duration::from_secs(4);
                while before.is_some() && place() == before && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(300));
                }
                let _ = tx.send(Msg::List(read_list(&self.shared, &self.tv)));
                said
            }
            Action::ListOpen { at, show } => {
                let pkg = lock(&self.shared.pkg).clone().unwrap_or_default();
                let player = crate::provider::for_package(&pkg).and_then(|p| p.player()).filter(|p| p.has_list());
                let Some(p) = player else { return Err(crate::error::Error::Failed("the app in front has no list to browse".into())) };
                // on the app's screen too, if asked (not reaching it isn't
                // a reason not to browse)
                let shown = if show { p.show_at(&self.tv, &at).or_fallback().err().map(|e| format!("couldn't show it on the TV: {e}")) } else { None };
                // read lately (or ahead, in a lull): at once
                let kept = lock(&self.shared.ahead).get(&at);
                let l = match kept {
                    Some(l) => {
                        crate::tlog!("list {at}: read ahead");
                        Ok(Some(l))
                    }
                    None => p.list_at(&self.tv, &at).or_fallback().map_err(|e| e.to_string()),
                };
                if let Ok(Some(l)) = &l {
                    lock(&self.shared.ahead).put(&at, l.clone());
                }
                let _ = tx.send(Msg::List(l));
                shown.unwrap_or_default()
            }
            Action::Replugged => {
                // the panels the plugins on now offer; what's in front and
                // what it's playing are read again after any action
                let panels = crate::panel::all().iter().filter(|p| (p.available)(&self.tv)).map(|p| p.id).collect();
                let _ = tx.send(Msg::Panels(panels));
                String::new()
            }
            Action::Refresh => "refreshed".into(),
            // the refresh is woken after every action: nothing more to do
            Action::Wake => String::new(),
            // other lanes' actions don't come here
            Action::PairStart(id) => {
                let finish = match crate::pairing::by_id(id).and_then(|p| p.start(&self.tv)) {
                    Some(started) => started?,
                    None => return Err(crate::error::Error::Failed(format!("can't pair with {id} from here (try 'tveee pair {id}')"))),
                };
                self.pairing = Some((id, finish));
                let _ = tx.send(Msg::AskPin);
                "the TV is showing a PIN: type it in".into()
            }
            Action::PairFinish(pin) => {
                let Some((id, finish)) = self.pairing.take() else { return Err(crate::error::Error::Failed("pairing: start again (P)".into())) };
                let saved = finish(&self.tv, &pin)?;
                crate::pairing::save(id, &self.tv.ip, &saved)?;
                "paired with the TV".into()
            }
            Action::Key(_)
            | Action::Text(_)
            | Action::LoadGuide
            | Action::LoadList
            | Action::Listing { .. }
            | Action::CheckRunning
            | Action::PrefetchInfo
            | Action::ListAhead(_)
            | Action::WatchPanel(..)
            | Action::PreviewPanel(_)
            | Action::WatchSystem(_)
            | Action::WatchList(_) => String::new(),
        })
    }
}

/// Run listing action `id` with `args`: all its rows (or why not).
pub fn listing(tv: &Tv, id: &'static str, args: Vec<String>) -> Listed {
    let found = crate::actions::installed().and_then(|all| crate::actions::find(all, id));
    let (rows, what) = match found.map(|a| a.run) {
        Some(crate::actions::Run::List(f)) => match f(&crate::actions::Cx { tv, front: true }, &args) {
            Ok(l) => (Ok(l.rows), l.what),
            Err(e) => (Err(e.to_string()), ""),
        },
        _ => (Err(format!("no list '{id}' here")), ""),
    };
    Listed { id, args, rows, what }
}

/// The app in front's list, if its player has one and is showing it.
pub fn read_list(shared: &Shared, tv: &Tv) -> std::result::Result<Option<crate::provider::ContextList>, String> {
    let pkg = lock(&shared.pkg).clone();
    let Some(player) = pkg.as_deref().and_then(crate::provider::for_package).and_then(|p| p.player()).filter(|p| p.has_list()) else { return Ok(None) };
    player.list(tv).or_fallback().map_err(|e| e.to_string())
}

/// The read lane: things the user is waiting to see, kept apart from
/// actions so a slow read doesn't hold one up.
pub fn reads(shared: &Shared, actions: &Receiver<Action>, tx: &Sender<Msg>) {
    let tv = &shared.tv();
    while let Ok(first) = actions.recv() {
        let mut queued = vec![first];
        queued.extend(actions.try_iter());
        queued.dedup();
        for a in queued {
            match a {
                Action::LoadGuide => {
                    let _ = tx.send(Msg::Guide(load_guide(tv).map_err(|e| e.to_string())));
                }
                Action::LoadList => {
                    let _ = tx.send(Msg::List(read_list(shared, tv)));
                }
                Action::Listing { id, args } => {
                    let _ = tx.send(Msg::Listing(listing(tv, id, args)));
                }
                // the launcher is open: its apps can't wait for a lull
                Action::CheckRunning => std::thread::scope(|sc| {
                    // side by side: neither needs the other
                    sc.spawn(|| send_apps(shared, tv, tx));
                    send_running(tv, tx);
                }),
                _ => {}
            }
        }
    }
}

/// The background lane: work nobody is waiting for, each piece only once the
/// user has paused ([`LULL`]): the launcher's apps and what can be searched,
/// reading the guide ahead of it being opened, and its descriptions when
/// asked to.
pub fn background(shared: &Shared, asked: &Receiver<Action>, tx: Sender<Msg>) {
    let tv = shared.tv();
    // the panels there are to offer (Ambilight: one quick, public read)
    let panels = crate::panel::all().iter().filter(|p| (p.available)(&tv)).map(|p| p.id).collect();
    if tx.send(Msg::Panels(panels)).is_err() {
        return;
    }
    // the launcher's apps (unless opening the launcher got them first), then
    // the apps the search box can search
    loop {
        if !shared.wait_idle() {
            return;
        }
        if send_apps(shared, &tv, &tx) {
            break;
        }
        std::thread::sleep(REFRESH);
    }
    if !shared.wait_idle() {
        return;
    }
    let found = search::searchable(&tv).unwrap_or_default();
    *lock(&shared.searchable) = found.clone();
    if tx.send(Msg::Searchable(found)).is_err() {
        return;
    }
    // apps' own names, for those tveee only knows by package: when some
    // turn up, the launcher again with them (on a TV that can't say,
    // nothing changes)
    if !shared.wait_idle() {
        return;
    }
    if crate::labels::refresh(&tv).unwrap_or(0) > 0
        && let Some(rows) = app_rows(shared, &tv)
    {
        let _ = tx.send(Msg::Apps(rows));
    }
    // nothing more to tell the ui: don't keep it waiting on quit
    drop(tx);
    let warm_guide = |tv: &Tv| {
        // the programmes (cached), not the favourites sync that opening the guide does
        if let Some(g) = live_provider().and_then(|p| p.guide()) {
            let _ = g.now_next(&crate::provider::Cx { tv }, crate::builtin::guide::now());
        }
    };
    let mut warmed: Option<Instant> = None;
    loop {
        // asked for (descriptions), or every so often: keep the guide warm
        let a = match asked.recv_timeout(Duration::from_secs(60)) {
            Ok(a) => Some(a),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        // several asks waiting: the lists asked for last are the ones wanted
        let a = a.map(|first| {
            asked.try_iter().fold(first, |last, next| if matches!(next, Action::ListAhead(_)) || !matches!(last, Action::ListAhead(_)) { next } else { last })
        });
        if !shared.wait_idle() {
            return;
        }
        match a {
            Some(Action::ListAhead(ats)) => {
                let pkg = lock(&shared.pkg).clone().unwrap_or_default();
                let player = crate::provider::for_package(&pkg).and_then(|p| p.player()).filter(|p| p.has_list());
                for at in ats {
                    let (Some(p), false) = (player, lock(&shared.ahead).has(&at)) else { continue };
                    // the user's back: what they do comes first
                    if !shared.wait_idle() {
                        return;
                    }
                    if let Ok(Some(l)) = p.list_at(&tv, &at).or_fallback() {
                        crate::tlog!("list {at}: read ahead");
                        lock(&shared.ahead).put(&at, l);
                    }
                }
            }
            Some(Action::PrefetchInfo) => {
                // reads (and caches) every description; any one will do to start it
                if let Some(g) = live_provider().and_then(|p| p.guide()) {
                    let _ = g.info(&crate::provider::Cx { tv: &tv }, 0, 0);
                }
            }
            Some(_) => {}
            None if warmed.is_none_or(|w| w.elapsed() >= Duration::from_secs(20 * 60)) => {
                warm_guide(&tv);
                warmed = Some(Instant::now());
            }
            None => {}
        }
    }
}

/// The prefetch lane: what's playing read ahead ([`Refresher::prefetch`]):
/// its details (a YouTube video's, through yt-dlp, kept once read), once
/// the user pauses, so its list opens at once. Of the videos asked for
/// while waiting, only the last; nothing else waits in front of it.
pub fn prefetch_lane(shared: &Shared, asked: &Receiver<String>) {
    let tv = shared.tv();
    while let Ok(first) = asked.recv() {
        let link = asked.try_iter().last().unwrap_or(first);
        if !shared.wait_idle() {
            return;
        }
        // another came while waiting: that one
        let link = asked.try_iter().last().unwrap_or(link);
        // still worth it: the option on, and the app in front reads ahead
        let pkg = lock(&shared.pkg).clone().unwrap_or_default();
        let hook = crate::provider::for_package(&pkg).and_then(|p| p.details()).filter(|d| d.read_ahead());
        if let (Some(d), true) = (hook, crate::options::get(crate::options::PREFETCH_YOUTUBE)) {
            match d.details(&tv, &link) {
                Ok(_) => crate::tlog!("{link}: details read ahead"),
                Err(e) => crate::tlog!("{link}: details not read ahead: {e}"),
            }
        }
    }
}

/// Whether to ask for `link`'s details to be read ahead: something's
/// playing, it's not the one asked for last, its app reads ahead, and the
/// option is on.
pub fn wants_prefetch(last: Option<&str>, link: Option<&str>, reads_ahead: bool, on: bool) -> bool {
    link.is_some_and(|l| last != Some(l)) && reads_ahead && on
}

/// After a push connection ends or can't be made, how long before trying
/// that app again (Kodi not running, say).
const PUSH_RETRY: Duration = Duration::from_secs(10);

/// The push lane: while the app in front can say when playback changes
/// (Kodi, YouTube: [`crate::provider::Player::watch`]), the refresh is woken
/// as soon as it does, rather than up to a second later.
pub fn push_lane(shared: &Shared, wake: &Sender<()>) {
    use crate::provider::Outcome;
    let tv = shared.tv();
    // the app given up on lately, and when
    let mut resting: Option<(String, Instant)> = None;
    while !shared.stopping() {
        let pkg = lock(&shared.pkg).clone();
        let player = pkg.as_deref().and_then(crate::provider::for_package).and_then(|p| p.player());
        let (Some(pkg), Some(player)) = (pkg, player) else {
            std::thread::sleep(REFRESH);
            continue;
        };
        if resting.as_ref().is_some_and(|(p, at)| *p == pkg && at.elapsed() < PUSH_RETRY) {
            std::thread::sleep(REFRESH);
            continue;
        }
        let still = || !shared.stopping() && lock(&shared.pkg).as_deref() == Some(pkg.as_str());
        let changed = |what: &str| {
            crate::tlog!("push: {pkg}: {what}");
            let _ = wake.send(());
        };
        let outcome = player.watch(&tv, &changed, &still);
        if let Outcome::Failed(e) = &outcome {
            crate::tlog!("push: {pkg}: {e}");
        }
        // it ended with the app still in front: it can't push now
        if still() {
            resting = Some((pkg, Instant::now()));
        }
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn lists_read_ahead_are_kept_a_while() {
        use super::*;
        let mut a = Ahead::default();
        assert!(a.get("music||").is_none());
        let l = crate::provider::ContextList {
            title: "Music".into(),
            kind: "folder",
            key: "10502|".into(),
            items: Vec::new(),
            playing: None,
            at: None,
            up: None,
            reopen: None,
            crumbs: Vec::new(),
            crumbs_whole: true,
            location: None,
            open_location: None,
            browsed: true,
        };
        a.put("music||", l.clone());
        assert!(a.has("music||") && a.get("music||").is_some_and(|x| x.title == "Music"));
        // no more than AHEAD_MAX: the oldest goes
        for n in 0..AHEAD_MAX + 3 {
            a.put(&format!("music||{n}"), l.clone());
        }
        assert!(a.lists.len() <= AHEAD_MAX);
        assert!(!a.has("music||"));
    }

    #[test]
    fn opening_reads_now() {
        use super::*;
        let shared = Shared::new("192.0.2.1".into(), Arc::new(AtomicBool::new(false)));
        let (to_route, from_ui) = std::sync::mpsc::channel();
        let (act_tx, act_rx) = std::sync::mpsc::channel();
        let (read_tx, read_rx) = std::sync::mpsc::channel();
        for a in [Action::WatchList(true), Action::WatchList(false), Action::WatchSystem(true), Action::LoadList, Action::Volume(1)] {
            to_route.send(a).unwrap();
        }
        drop(to_route);
        route(&from_ui, &shared, &[(Lane::Act, act_tx), (Lane::Read, read_tx)]);
        // opened: a read now (twice: the list, the system panel); closed: nothing
        let acts: Vec<Action> = act_rx.try_iter().collect();
        assert_eq!(acts, vec![Action::Wake, Action::Wake, Action::Volume(1)]);
        assert_eq!(read_rx.try_iter().collect::<Vec<_>>(), vec![Action::LoadList]);
        // and what the refresh reads is set
        assert!(!shared.list_watch.load(Ordering::Relaxed) && shared.system_watch.load(Ordering::Relaxed));
    }

    #[test]
    fn low_bandwidth_waits() {
        use std::time::Duration;
        let secs = Duration::from_secs;
        // just after the user did something: a second, low bandwidth or not
        assert_eq!(super::next_wait(true, None, secs(2)), secs(1));
        assert_eq!(super::next_wait(true, None, secs(6)), secs(4));
        let next_wait = |low, left| super::next_wait(low, left, secs(60));
        // responsive: every second, whatever plays
        assert_eq!(next_wait(false, None), secs(1));
        assert_eq!(next_wait(false, Some(secs(30))), secs(1));
        // low bandwidth: every four, or just after the end when that's sooner
        assert_eq!(next_wait(true, None), secs(4));
        assert_eq!(next_wait(true, Some(secs(60))), secs(4));
        assert_eq!(next_wait(true, Some(Duration::from_millis(2000))), Duration::from_millis(2500));
        assert_eq!(next_wait(true, Some(secs(0))), secs(1));
    }

    #[test]
    fn time_left_of_what_plays() {
        use crate::devtools::Progress;
        use std::time::Duration;
        let mut a = crate::nowplaying::Activity::just("Listening in Kodi");
        a.progress = Some(Progress { position: 200.0, duration: Some(213.0), paused: false, rate: 1.0 });
        assert_eq!(super::time_left(Some(&a), Duration::from_secs(3)), Some(Duration::from_secs(10)));
        // paused, no length, nothing: no end to wait for
        a.progress = Some(Progress { position: 200.0, duration: Some(213.0), paused: true, rate: 1.0 });
        assert_eq!(super::time_left(Some(&a), Duration::ZERO), None);
        a.progress = Some(Progress { position: 200.0, duration: None, paused: false, rate: 1.0 });
        assert_eq!(super::time_left(Some(&a), Duration::ZERO), None);
        assert_eq!(super::time_left(None, Duration::ZERO), None);
    }

    #[test]
    fn system_read_when_shown() {
        use std::time::Duration;
        // not shown: never
        assert!(!super::system_wanted(false, false, None));
        // shown: every refresh, or with low bandwidth every ten seconds
        assert!(super::system_wanted(true, false, Some(Duration::from_secs(1))));
        assert!(!super::system_wanted(true, true, Some(Duration::from_secs(4))));
        assert!(super::system_wanted(true, true, Some(Duration::from_secs(10))));
        assert!(super::system_wanted(true, true, None));
    }
}

#[cfg(test)]
mod read_ahead_tests {
    use super::*;

    #[test]
    fn a_new_video_is_read_ahead_once() {
        let v = "https://www.youtube.com/watch?v=aaaaaaaaaaa";
        assert!(wants_prefetch(None, Some(v), true, true));
        // asked already
        assert!(!wants_prefetch(Some(v), Some(v), true, true));
        // another video
        assert!(wants_prefetch(Some(v), Some("https://www.youtube.com/watch?v=bbbbbbbbbbb"), true, true));
        // nothing playing; an app that doesn't read ahead (Kodi); the option off
        assert!(!wants_prefetch(None, None, true, true));
        assert!(!wants_prefetch(None, Some(v), false, true));
        assert!(!wants_prefetch(None, Some(v), true, false));
    }
}
