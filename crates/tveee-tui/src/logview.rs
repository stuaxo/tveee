//! The log pop-up: what tveee did lately, newest at the bottom. A line is
//! highlighted and moved with the list keys; whole lines are selected
//! (shift+↑/↓, v then the arrows, a click and shift+click or a drag) and
//! copied (y or ⏎); s saves the lines shown to a file, its name asked for.
//! / filters (lines with every word typed); tab changes log: tveee's own,
//! the TV's (logcat, streamed from opening the log until the top bar's
//! `[x] logging` stops it, even with the log closed), or the TV's through a
//! plugin's filter (NetTV). Every filter is applied here, over the lines
//! kept, as the log is drawn: live.
//!
//! Lines are known by their number since tveee started
//! ([`tveee_core::log::recent_numbered`]; the TV's since the log was opened,
//! [`tveee_core::tvlogs::Tail`]), so a highlight and a selection stay on
//! their lines while newer ones arrive, filtered or not.

use super::*;

/// A day's date and the time, local, as a file name's part: 20261127-2130.
pub fn stamp(unix: i64, offset: i64) -> String {
    let t = unix + offset;
    let (days, secs) = (t.div_euclid(86400), t.rem_euclid(86400));
    // days since 1970-01-01 to a civil date (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}-{:02}{:02}", secs / 3600, secs % 3600 / 60)
}

/// The file name offered for saving the log.
pub fn default_log_name() -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    format!("tveee-log-{}.txt", stamp(now, tveee_core::builtin::guide::utc_offset()))
}

/// Where a typed name points: `~/` is home; anything else as typed
/// (relative: where tveee was started).
pub fn log_path(name: &str) -> std::path::PathBuf {
    match (name.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => std::path::PathBuf::from(home).join(rest),
        _ => std::path::PathBuf::from(name),
    }
}

/// The lines of `view` numbered from `a` to `b` (either way round), joined.
pub fn lines_between(view: &[(usize, String)], a: usize, b: usize) -> String {
    let (lo, hi) = (a.min(b), a.max(b));
    view.iter().filter(|(n, _)| (lo..=hi).contains(n)).map(|(_, l)| l.as_str()).collect::<Vec<_>>().join("\n")
}

/// Whether `line` has every word of `filter` (any case): the rule listings
/// and the command line use too.
pub fn matches(line: &str, filter: &str) -> bool {
    tveee_core::actions::words_match(line, filter)
}

/// Where line `n` is in `view` (numbers going up): its own place, or the
/// next line's that is (the last if none is).
pub fn place(view: &[(usize, String)], n: usize) -> usize {
    view.partition_point(|(m, _)| *m < n).min(view.len().saturating_sub(1))
}

/// The log pop-up's own state.
pub struct LogView {
    /// The log as it was before saving it was asked for (back to it after).
    pub back: Option<Overlay>,
    /// The top line shown (by number), so the view only moves as far as
    /// keeps the highlight in it.
    pub top: Option<usize>,
    /// A drag over the lines started (it selects).
    pub drag: bool,
    /// The file name ⏎ was pressed for that's there already (⏎ again
    /// writes over it).
    pub save_confirm: Option<String>,
    /// The file name being typed to save the log to.
    pub save_name: String,
    /// Which log: 0 tveee's own, 1 the TV's (logcat), else the TV's through
    /// a plugin's filter (`filters[n - 2]`).
    pub source: usize,
    /// The TV's logcat being streamed (logging): opening the log starts
    /// it, and it goes on after it's closed until stopped (the top bar's
    /// `[x] logging`). Every tab but tveee's is it, filtered here as drawn.
    pub stream: Option<tveee_core::tvlogs::Stream>,
    /// The lines streamed, kept while logging is stopped (and added to when
    /// it starts again).
    pub capture: Arc<std::sync::Mutex<tveee_core::tvlogs::StreamState>>,
    /// Logging was stopped: opening the log doesn't start it again.
    pub stopped: bool,
    /// Logging has been started (the top bar's toggle shows from then on).
    pub started: bool,
    /// Logging stopped: tveee's own log is shown up to this line (by
    /// number), as the TV's stops where it was.
    pub paused_at: Option<usize>,
    /// Only the lines with all these words (any case).
    pub filter: String,
    /// The filter is being typed (`/`).
    pub typing: bool,
    /// The plugins' filters: None, those installed; tests give their own.
    pub filters: Option<&'static [tveee_core::tvlogs::LogFilter]>,
    /// Stream the TV's logcat when logging (tests don't).
    pub live: bool,
}

impl Default for LogView {
    fn default() -> Self {
        LogView {
            back: None,
            top: None,
            drag: false,
            save_confirm: None,
            save_name: String::new(),
            source: 0,
            stream: None,
            capture: Arc::default(),
            stopped: false,
            started: false,
            paused_at: None,
            filter: String::new(),
            typing: false,
            filters: None,
            live: true,
        }
    }
}

/// The log shown, as of now.
pub struct Shown {
    /// Its lines that pass the filters, with their numbers (going up).
    pub view: Vec<(usize, String)>,
    /// How many lines it has before the typed filter.
    pub total: usize,
    /// What to say when there are no lines to show.
    pub empty: String,
    /// How streaming goes, when that's worth saying (connecting, dropped).
    pub status: Option<String>,
}

impl App {
    /// The plugins' filters onto the TV's log.
    pub(super) fn log_filters(&self) -> &'static [tveee_core::tvlogs::LogFilter] {
        self.log.filters.unwrap_or_else(tveee_core::tvlogs::all)
    }

    /// The log tab that shows what listing action `id` lists (a filter's
    /// `command`), if one does.
    pub(super) fn log_tab_for(&self, id: &str) -> Option<usize> {
        self.log_filters().iter().position(|f| f.command == Some(id)).map(|i| i + 2)
    }

    /// Open the log on tab `i`, following its newest lines, no filter typed.
    pub(super) fn open_log_on(&mut self, i: usize) {
        self.log.filter.clear();
        self.log.typing = false;
        self.log_tab(i);
    }

    /// The log tabs: tveee's, the TV's, then the plugins' filters onto it.
    pub(super) fn log_tabs(&self) -> Vec<&'static str> {
        ["tveee", "logcat"].into_iter().chain(self.log_filters().iter().map(|f| f.name)).collect()
    }

    /// Start logging: the TV's logcat streamed (adding to what was logged
    /// before), tveee's own shown as it comes.
    pub(super) fn start_logging(&mut self) {
        self.log.stopped = false;
        self.log.started = true;
        self.log.paused_at = None;
        if self.log.stream.is_none() && self.log.live {
            let packages = self.log_filters().iter().flat_map(|f| f.packages.iter().copied()).collect();
            let tv = tveee_core::tv::Tv { ip: self.ip.clone() };
            self.log.stream = Some(tveee_core::tvlogs::Stream::resume(tv, packages, self.log.capture.clone()));
        }
    }

    /// Stop logging: the TV's stream stops, and the log view's tabs (tveee's
    /// own too) stay as they are; what was logged is kept.
    pub(super) fn stop_logging(&mut self) {
        if let Some(s) = self.log.stream.take() {
            self.log.capture = s.state.clone();
        }
        let (first, lines) = tveee_core::log::recent_numbered();
        self.log.paused_at = Some(first + lines.len());
        self.log.stopped = true;
    }

    /// Logging on or off (the top bar's `[x] logging`, L in the log).
    pub(super) fn toggle_logging(&mut self) {
        if self.log.stopped {
            self.start_logging();
            self.note = "logging: the log shows new lines again (and those in between)".into();
        } else {
            self.stop_logging();
            self.note = "logging stopped: no new lines; those logged are kept".into();
        }
    }

    /// The top bar's logging toggle: on, off, or not shown (never started).
    pub(super) fn logging(&self) -> Option<bool> {
        self.log.started.then_some(!self.log.stopped)
    }

    /// The log shown: tveee's own, or the TV's through the tab's filter;
    /// then the typed filter. All of it here, over what's been streamed, so
    /// it's live. Opening the log starts logging, unless it was stopped.
    pub(super) fn log_shown(&mut self) -> Shown {
        let filters = self.log_filters();
        if self.log.source > filters.len() + 1 {
            self.log.source = 0;
        }
        if !self.log.stopped && (self.log.stream.is_none() || !self.log.started) {
            self.start_logging();
        }
        let logging = !self.log.stopped;
        let state = self.log.stream.as_ref().map_or_else(|| self.log.capture.clone(), |s| s.state.clone());
        let typed = &self.log.filter;
        let (view, total, empty, status) = if self.log.source == 0 {
            // stopped: only what came before
            let (first, lines) = tveee_core::log::recent_numbered();
            let upto = self.log.paused_at.unwrap_or(usize::MAX);
            let lines: Vec<(usize, String)> = lines.into_iter().enumerate().map(|(i, l)| (first + i, l)).take_while(|(n, _)| *n < upto).collect();
            let total = lines.len();
            let view = lines.into_iter().filter(|(_, l)| matches(l, typed)).collect();
            (view, total, "nothing logged yet".to_string(), (!logging).then(|| "logging stopped".to_string()))
        } else {
            let tab = self.log.source.checked_sub(2).and_then(|i| filters.get(i));
            let s = state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut total = 0;
            let view: Vec<(usize, String)> = s
                .tail
                .lines
                .iter()
                .enumerate()
                .filter(|(_, l)| tab.is_none_or(|f| f.keeps(l, &s.pids)))
                .inspect(|_| total += 1)
                .filter(|(_, l)| matches(l, typed))
                .map(|(i, l)| (s.tail.first + i, l.clone()))
                .collect();
            let status = match (logging, &s.error, s.connected) {
                (false, ..) => Some("logging stopped".to_string()),
                (true, Some(e), _) => Some(format!("logcat: {e}; trying again")),
                (true, None, false) => Some("connecting to the TV's logcat…".to_string()),
                (true, None, true) => None,
            };
            let empty = match (logging, s.connected || !s.tail.lines.is_empty(), tab) {
                (false, false, _) => "logging is off: [ ] logging in the top bar starts it".to_string(),
                (true, false, _) => "connecting to the TV's logcat…".to_string(),
                (_, true, Some(f)) => format!("no {} lines in the TV's log yet", f.name),
                (_, true, None) => "nothing in the TV's log yet".to_string(),
            };
            (view, total, empty, status)
        };
        let empty = if total > 0 && view.is_empty() { "no lines match the filter".to_string() } else { empty };
        Shown { view, total, empty, status }
    }

    /// Keys in the log: the list keys move the highlight (shift: select),
    /// v starts or ends a selection, y/⏎ copy, s saves, / filters, tab
    /// changes log, f follows the newest or stops, End follows the newest, Esc lets go of a selection,
    /// then the filter, then closes.
    ///
    /// Its keys are listed in keys.rs, "the log": they're handled here, not
    /// from that table, so change the rows with this.
    pub(super) fn logs_key(&mut self, at: Option<usize>, from: Option<usize>, code: KeyCode, mods: KeyModifiers) {
        if self.log.typing {
            match code {
                KeyCode::Enter => self.log.typing = false,
                KeyCode::Esc => {
                    self.log.typing = false;
                    self.log.filter.clear();
                }
                KeyCode::Backspace => _ = self.log.filter.pop(),
                KeyCode::Char('u') if mods.contains(KeyModifiers::CONTROL) => self.log.filter.clear(),
                KeyCode::Char(c) if !mods.contains(KeyModifiers::CONTROL) => self.log.filter.push(c),
                _ => {}
            }
            return;
        }
        let view = self.log_shown().view;
        let n = view.len();
        let number = |i: usize| view.get(i.min(n.saturating_sub(1))).map(|(m, _)| *m);
        // the highlight: following the newest, it starts on it
        let cur_i = at.map_or(n.saturating_sub(1), |a| place(&view, a));
        let cur = number(cur_i);
        let shift = mods.contains(KeyModifiers::SHIFT);
        let to = match code {
            KeyCode::Up => number(cur_i.saturating_sub(1)),
            KeyCode::Down => number(cur_i + 1),
            KeyCode::PageUp => number(cur_i.saturating_sub(listnav::PAGE)),
            KeyCode::PageDown => number(cur_i + listnav::PAGE),
            KeyCode::Home => number(0),
            _ => None,
        };
        if let Some(to) = to {
            // shift (or a selection started with v) selects from where it was
            let from = if shift { from.or(cur) } else { from };
            self.overlay = Overlay::Logs { at: Some(to), from };
            return;
        }
        match code {
            KeyCode::End => self.overlay = Overlay::Logs { at: None, from: None },
            // follow the newest, or stop where it is
            KeyCode::Char('f') => self.overlay = if at.is_none() { Overlay::Logs { at: cur, from: None } } else { Overlay::Logs { at: None, from: None } },
            KeyCode::Char('/') => self.log.typing = true,
            KeyCode::Tab | KeyCode::BackTab => {
                let count = self.log_tabs().len();
                self.log_tab(if code == KeyCode::Tab { (self.log.source + 1) % count } else { (self.log.source + count - 1) % count });
            }
            KeyCode::Char('L') => self.toggle_logging(),
            KeyCode::Char('v') => self.overlay = Overlay::Logs { at: cur, from: if from.is_some() { None } else { cur } },
            KeyCode::Char('y') | KeyCode::Enter => {
                let Some(cur) = cur else { return };
                let text = lines_between(&view, from.unwrap_or(cur), cur);
                let n = text.lines().count();
                self.note = links::copy_text(&text, &format!("{n} {}", if n == 1 { "line" } else { "lines" }));
                self.overlay = Overlay::Logs { at: Some(cur), from: None };
            }
            KeyCode::Char('s') => {
                self.log.back = Some(Overlay::Logs { at, from });
                self.log.save_confirm = None;
                self.log.save_name = default_log_name();
                self.overlay = Overlay::SaveLog;
            }
            KeyCode::Esc if from.is_some() => self.overlay = Overlay::Logs { at, from: None },
            KeyCode::Esc if !self.log.filter.is_empty() => self.log.filter.clear(),
            // closed: logging goes on (the top bar stops it)
            KeyCode::Esc | KeyCode::Char('q') => self.overlay = Overlay::None,
            _ => {}
        }
    }

    /// Show log tab `i` (see [`App::log_tabs`]), following its newest lines.
    pub(super) fn log_tab(&mut self, i: usize) {
        if i < self.log_tabs().len() {
            self.log.source = i;
            self.log.top = None;
            self.overlay = Overlay::Logs { at: None, from: None };
        }
    }

    /// A click on log line `n`: highlighted; with shift, or dragged to,
    /// selected from where the highlight was.
    pub(super) fn log_click(&mut self, n: usize, extend: bool) {
        let Overlay::Logs { at, from } = self.overlay else { return };
        self.overlay = if extend {
            let cur = at.or_else(|| self.log_shown().view.last().map(|(m, _)| *m)).unwrap_or(n);
            Overlay::Logs { at: Some(n), from: from.or(Some(cur)) }
        } else {
            Overlay::Logs { at: Some(n), from: None }
        };
    }

    /// Typing the file to save the log to: ⏎ saves (asking again before
    /// writing over a file), Esc goes back to the log.
    ///
    /// Its keys are listed in keys.rs, "saving the log": they're handled here, not
    /// from that table, so change the rows with this.
    pub(super) fn save_log_key(&mut self, code: KeyCode, mods: KeyModifiers) {
        match code {
            KeyCode::Esc => self.overlay = self.log.back.take().unwrap_or(Overlay::None),
            KeyCode::Enter => {
                let name = self.log.save_name.trim().to_string();
                if name.is_empty() {
                    self.note = "type a file name to save the log to".into();
                    return;
                }
                let path = log_path(&name);
                if path.exists() && self.log.save_confirm.as_deref() != Some(name.as_str()) {
                    self.note = format!("{} is there already: ⏎ again writes over it", path.display());
                    self.log.save_confirm = Some(name);
                    return;
                }
                // the lines shown: this log's, filtered
                let lines: Vec<String> = self.log_shown().view.into_iter().map(|(_, l)| l).collect();
                let mut text = lines.join("\n");
                text.push('\n');
                self.note = match std::fs::write(&path, text) {
                    Ok(()) => format!("saved {} lines of the log to {}", lines.len(), path.display()),
                    Err(e) => format!("couldn't save the log to {}: {e}", path.display()),
                };
                self.log.save_confirm = None;
                self.overlay = self.log.back.take().unwrap_or(Overlay::None);
            }
            KeyCode::Backspace => {
                self.log.save_name.pop();
                self.log.save_confirm = None;
            }
            KeyCode::Char('u') if mods.contains(KeyModifiers::CONTROL) => self.log.save_name.clear(),
            KeyCode::Char(c) if !mods.contains(KeyModifiers::CONTROL) => {
                self.log.save_name.push(c);
                self.log.save_confirm = None;
            }
            _ => {}
        }
    }

    pub(super) fn draw_logs(&mut self, f: &mut Frame, at: Option<usize>, from: Option<usize>) {
        let area = f.area();
        let r = ratatui::layout::Rect {
            x: area.x + area.width / 20,
            y: area.y + area.height / 10,
            width: area.width - area.width / 10,
            height: area.height - area.height / 5,
        };
        let Shown { view, total, empty, status } = self.log_shown();
        let room = usize::from(r.height.saturating_sub(2)).max(1);
        let n = view.len();
        // the top line shown: following the newest, the end; else moved
        // only as far as keeps the highlight in view
        let top = match at {
            None => n.saturating_sub(room),
            Some(cur) => {
                let cur = place(&view, cur);
                let top = self.log.top.map_or(cur, |t| place(&view, t));
                let top = if cur < top {
                    cur
                } else if cur >= top + room {
                    cur + 1 - room
                } else {
                    top
                };
                top.min(n.saturating_sub(room))
            }
        };
        self.log.top = at.and(view.get(top).map(|(m, _)| *m));
        let (lo, hi) = match (at, from) {
            (Some(cur), Some(f)) => (cur.min(f), cur.max(f)),
            (Some(cur), None) => {
                let cur = view.get(place(&view, cur)).map_or(cur, |(m, _)| *m);
                (cur, cur)
            }
            _ => (usize::MAX, 0),
        };
        let mut rows: Vec<usize> = Vec::new();
        let shown: Vec<Line> = if view.is_empty() {
            vec![Line::from(empty).italic()]
        } else {
            view[top..(top + room).min(n)]
                .iter()
                .map(|(m, text)| {
                    rows.push(*m);
                    let line = Line::from(text.clone());
                    if (lo..=hi).contains(m) { line.reversed() } else { line }
                })
                .collect()
        };
        f.render_widget(ratatui::widgets::Clear, r);
        let picked = view.iter().filter(|(m, _)| (lo..=hi).contains(m)).count();
        let filtered = if self.log.filter.is_empty() { String::new() } else { format!(" of {total}") };
        let where_ = match (at, from) {
            (None, _) => format!("{n}{filtered} lines, following the newest"),
            (Some(_), Some(_)) => format!("{picked} lines selected"),
            (Some(_), None) => format!("line {} of {n}{filtered}", (place(&view, lo) + 1).min(n)),
        };
        // the logs on offer, the one shown standing out
        let mut title: Vec<Span> = vec![Span::raw(" log ")];
        // each tab clickable where it's drawn (the title starts after the corner)
        let mut tab_hits = Vec::new();
        let mut x = r.x + 1 + 5;
        for (i, name) in self.log_tabs().into_iter().enumerate() {
            let w = u16::try_from(name.chars().count() + 2).unwrap_or(0);
            let width = w.min(r.right().saturating_sub(1).saturating_sub(x));
            if width > 0 {
                tab_hits.push((ratatui::layout::Rect { x, y: r.y, width, height: 1 }, Hit::LogTab(i)));
            }
            x = x.saturating_add(w);
            title.push(if i == self.log.source {
                Span::styled(format!(" {name} "), Style::new().fg(Color::Black).bg(Color::Blue).bold())
            } else {
                Span::styled(format!(" {name} "), Style::new().fg(Color::Gray))
            });
        }
        title.push(Span::raw(" "));
        title.push(Span::raw(format!("- {where_} ")));
        if let Some(s) = status {
            title.push(Span::styled(format!("{s} "), Style::new().fg(Color::Yellow)));
        } else if self.log.source == 0 && at.is_none() && from.is_none() && self.log.filter.is_empty() {
            title.push(Span::raw("(TVEEE_LOG=<file> keeps them) "));
        }
        // a filter typed or set: it, and only the keys for it (room for both)
        let keys = match (self.log.typing, self.log.filter.is_empty(), from.is_some()) {
            (true, _, _) => " ⏎ done  esc clears ".to_string(),
            (false, _, true) => " y copy them  s save the log ".to_string(),
            (false, false, false) => " / edits  esc clears ".to_string(),
            (false, true, false) => " tab log  / filter  f follow  shift/v select  y copy  s save ".to_string(),
        };
        let filter = match (self.log.typing, self.log.filter.is_empty()) {
            (true, _) => Line::from(vec![
                Span::raw(" filter: "),
                Span::styled(format!("{}█", self.log.filter), Style::new().fg(Color::White).bg(Color::DarkGray)),
                Span::raw(" "),
            ]),
            (false, false) => Line::from(vec![Span::raw(" filter: "), Span::styled(self.log.filter.clone(), Style::new().fg(Color::Yellow)), Span::raw(" ")]),
            (false, true) => Line::default(),
        };
        // top right: play/pause, showing what a click does (f too)
        let follow = if at.is_none() { " ⏸ " } else { " ▶ " };
        let block = Block::bordered()
            .title(Line::from(title))
            .title(Line::from(follow).right_aligned().style(Style::new().fg(Color::Black).bg(if at.is_none() { Color::Green } else { Color::Yellow })))
            .title_bottom(filter)
            .title_bottom(Line::from(keys).right_aligned())
            .border_style(Style::new().fg(Color::DarkGray));
        f.render_widget(Paragraph::new(shown).block(block), r);
        let bar = scrollbar(f, Bar::Log, r.right().saturating_sub(1), r.y + 1, r.height.saturating_sub(2), n, top);
        self.hits.push((r, Hit::Popup));
        self.hits.extend(tab_hits);
        let w = u16::try_from(Line::from(follow).width()).unwrap_or(3);
        self.hits.push((ratatui::layout::Rect { x: r.right().saturating_sub(w + 1), y: r.y, width: w, height: 1 }, Hit::LogFollow));
        self.hits.extend(bar.map(|b| (b.area, Hit::Scrollbar(b))));
        for (i, m) in rows.iter().enumerate() {
            let y = r.y + 1 + u16::try_from(i).unwrap_or(0);
            self.hits.push((ratatui::layout::Rect { x: r.x + 1, y, width: r.width.saturating_sub(2), height: 1 }, Hit::LogLine(*m)));
        }
    }

    pub(super) fn draw_save_log(&mut self, f: &mut Frame) {
        let what = match (self.log.source, self.log.filter.is_empty()) {
            (0, true) => "the log (all the lines kept)".to_string(),
            (0, false) => "the log's lines that match the filter".to_string(),
            (s, all) => {
                let name = self.log_tabs().get(s).copied().unwrap_or("logcat");
                let name = if name == "logcat" { "the TV's log".to_string() } else { format!("the TV's {name} lines") };
                if all { name } else { format!("{name} that match the filter") }
            }
        };
        let text = vec![
            Line::from(format!("Save {what} to:")),
            Line::from(vec![Span::styled(format!("{}█", self.log.save_name), Style::new().fg(Color::White).bg(Color::DarkGray))]),
            Line::default(),
            Line::from("~/ is your home; else where tveee was started").fg(Color::DarkGray),
        ];
        let r = popup(f, " save the log ", text, Color::Blue);
        self.hits.push((r, Hit::Popup));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps() {
        // 2026-11-27 21:30 UTC
        assert_eq!(stamp(1_795_815_000, 0), "20261127-2130");
        // an hour ahead
        assert_eq!(stamp(1_795_815_000, 3600), "20261127-2230");
        assert_eq!(stamp(0, 0), "19700101-0000");
        assert_eq!(stamp(951_782_400, 0), "20000229-0000");
    }

    #[test]
    fn lines_picked() {
        let view: Vec<(usize, String)> = [(10, "a"), (11, "b"), (13, "d"), (14, "e")].iter().map(|(n, l)| (*n, l.to_string())).collect();
        // lines 11 to 13, either way round: 12 is filtered out
        assert_eq!(lines_between(&view, 11, 13), "b\nd");
        assert_eq!(lines_between(&view, 13, 11), "b\nd");
        assert_eq!(lines_between(&view, 14, 14), "e");
        // gone (pushed out): what's left
        assert_eq!(lines_between(&view, 8, 10), "a");
        // where a line is, or the next one shown
        assert_eq!((place(&view, 11), place(&view, 12), place(&view, 99)), (1, 2, 3));
    }

    #[test]
    fn filtered_by_words() {
        assert!(matches("I/chromium( 123): [INFO:CONSOLE] hello", "console hello"));
        assert!(matches("anything", ""));
        assert!(!matches("I/chromium: hello", "console hello"));
    }

    #[test]
    fn paths() {
        assert_eq!(log_path("x.txt"), std::path::PathBuf::from("x.txt"));
        if let Some(home) = std::env::var_os("HOME") {
            assert_eq!(log_path("~/logs/x.txt"), std::path::PathBuf::from(home).join("logs/x.txt"));
        }
    }
}
