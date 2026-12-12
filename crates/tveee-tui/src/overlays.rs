//! Pop-ups over the main screen: help, the "more" menu, options, search,
//! text prompts, pairing PIN and "are you sure?".

use super::*;

/// What is drawn over the main screen, if anything.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Overlay {
    None,
    /// Typing the PIN the TV shows, to pair (the text is `App::prompt`).
    Pin,
    /// Changing the Ambilight: the highlighted row and option.
    Ambilight {
        row: usize,
        col: usize,
    },
    /// Typing a colour for option `col` of the dialog's lights row (0: all).
    AmbiColour {
        row: usize,
        col: usize,
    },
    Help(usize),
    /// The "more" menu, with the highlighted item.
    Menu(usize),
    /// "Are you sure?" for menu item N; `yes` is the highlighted answer.
    Confirm {
        id: &'static str,
        yes: bool,
    },
    /// "Type this on the TV?" for pasted text (`App::pasted`); `yes` is the
    /// highlighted answer.
    Paste {
        yes: bool,
    },
    /// Listing action `id`'s rows (`Run::List`): list `mode` of its
    /// modes, row `sel` (of those the filter keeps) highlighted.
    Listing {
        id: &'static str,
        mode: usize,
        sel: usize,
    },
    /// Picking one of action `id`'s choices (`Params::Choice`), `sel`
    /// highlighted.
    Choose {
        id: &'static str,
        sel: usize,
    },
    /// The command palette, with the highlighted match (what's typed is its
    /// own, `PaletteView::query`).
    Palette(usize),
    /// The log, scrolled up this many lines from the end.
    /// The log: line `at` (by its number) highlighted, or None following
    /// the newest; `from`: where a selection starts.
    Logs {
        at: Option<usize>,
        from: Option<usize>,
    },
    /// Typing the file to save the log to (the name is `LogView::save_name`).
    SaveLog,
    /// The app launcher: which tab, and the highlighted app in it.
    Apps {
        tab: AppTab,
        sel: usize,
    },
    /// Typing what action `id` needs (the text is `App::prompt`).
    Prompt(&'static str),
    /// Typing a search; N picks the app from `App::search_targets`.
    Search(usize),
    /// What to do with launcher row `sel` of `tab`; `at` is the highlighted choice.
    /// The list pane's link menu: item `sel`'s (a link), choice `at` (open,
    /// copy) highlighted; the list stays behind it.
    LinkMenu {
        sel: usize,
        at: usize,
    },
    AppActions {
        tab: AppTab,
        sel: usize,
        at: usize,
    },
    /// tveee's options, with N highlighted.
    Options(usize),
    /// The live TV guide on `tab`, with channel `at` (an id) highlighted;
    /// the filter typed is the guide's own (`GuideView::filter`).
    Guide {
        tab: GuideTab,
        at: u32,
    },
    /// The list the app in front shows (`t`), item `sel` (an index into it)
    /// highlighted; the filter typed is the pane's own (`ListPane::filter`).
    List {
        sel: usize,
    },
}

/// An app the search box can search in, and how.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchTarget {
    pub package: String,
    pub name: String,
    /// "search", "results link" or "keys" (typing into the app).
    pub method: &'static str,
}

/// The apps to offer, `first` (the app in front, or the launcher's pick)
/// leading, then everything with a proper search.
pub fn search_targets(first: Option<&str>, searchable: &[search::Searchable], skip_playback: bool) -> Vec<SearchTarget> {
    let name = |pkg: &str| apps::by_package(pkg).map_or_else(|| pkg.to_string(), |a| list_name(a.name));
    let mut out: Vec<SearchTarget> = Vec::new();
    let pkgs = first.into_iter().map(str::to_string).chain(searchable.iter().map(|s| s.package.clone()));
    // apps whose search only plays (the option on): not offered, even in front
    let plays_only = |p: &str| skip_playback && searchable.iter().any(|s| s.package == p && s.playback_only);
    for p in pkgs {
        // home screens have nothing to search
        if out.iter().any(|t| t.package == p) || apps::by_package(&p).is_some_and(|a| a.kind == apps::Kind::Launcher) || plays_only(&p) {
            continue;
        }
        out.push(SearchTarget { name: name(&p), method: search::method(searchable, &p), package: p });
    }
    out
}

/// Keys in the search box: Tab / ↑ / ↓ change the app; the rest edit the
/// query (as in [`prompt_key`]); Enter searches; Esc cancels.
///
/// Its keys are listed in keys.rs, "search": they're handled here, not
/// from that table, so change the rows with this.
pub fn search_key(at: usize, code: KeyCode, mods: KeyModifiers, text: &mut String, targets: &[SearchTarget]) -> (Overlay, Option<Action>) {
    let n = targets.len().max(1);
    match code {
        KeyCode::Tab | KeyCode::Down => (Overlay::Search((at + 1) % n), None),
        KeyCode::BackTab | KeyCode::Up => (Overlay::Search((at + n - 1) % n), None),
        KeyCode::Enter => match targets.get(at) {
            Some(t) if !text.trim().is_empty() => {
                (Overlay::None, Some(Action::Search { pkg: t.package.clone(), query: text.trim().to_string(), keys: t.method == "keys" }))
            }
            _ => (Overlay::Search(at), None),
        },
        _ => match prompt_key("", false, code, mods, text) {
            (Overlay::None, _) => (Overlay::None, None),
            _ => (Overlay::Search(at), None),
        },
    }
}

/// Keys while typing what action `id` needs: edit `text`; Enter runs it
/// with that, Esc cancels. Ctrl-U clears.
/// In a box asking for a volume or a position, ←/→ step it there and then
/// (the box staying open, typing still possible): what to send, if
/// `code` is a step for action `id`.
pub fn prompt_step(id: &str, code: KeyCode) -> Option<Action> {
    match (id, code) {
        ("media.volume", KeyCode::Left) => Some(Action::Volume(-2)),
        ("media.volume", KeyCode::Right) => Some(Action::Volume(2)),
        ("media.seek", KeyCode::Left) => Some(Action::Seek(-10.0)),
        ("media.seek", KeyCode::Right) => Some(Action::Seek(10.0)),
        _ => None,
    }
}

/// Its keys are listed in keys.rs, "a box asking for text": they're handled here, not
/// from that table, so change the rows with this.
pub fn prompt_key(id: &'static str, optional: bool, code: KeyCode, mods: KeyModifiers, text: &mut String) -> (Overlay, Option<Action>) {
    let here = Overlay::Prompt(id);
    match code {
        KeyCode::Esc => (Overlay::None, None),
        // nothing typed: run with no arguments if it takes none (`[words]`)
        KeyCode::Enter => match text.trim() {
            "" if optional => (Overlay::None, Some(Action::Run { id, args: Vec::new() })),
            "" => (here, None),
            t => (Overlay::None, Some(Action::Run { id, args: vec![t.to_string()] })),
        },
        KeyCode::Backspace => {
            text.pop();
            (here, None)
        }
        KeyCode::Char('u') if mods.contains(KeyModifiers::CONTROL) => {
            text.clear();
            (here, None)
        }
        KeyCode::Char(c) if !mods.contains(KeyModifiers::CONTROL) => {
            text.push(c);
            (here, None)
        }
        _ => (here, None),
    }
}

/// Pasted text, as one line (newlines and other control characters dropped).
pub fn paste_text(s: &str) -> String {
    s.trim_end_matches(['\n', '\r']).chars().map(|c| if c == '\n' || c == '\r' || c == '\t' { ' ' } else { c }).filter(|c| !c.is_control()).collect()
}

/// What a key does while an overlay is open: the new overlay, and maybe an
/// action to run. Esc (or the key that opened it) closes; it never quits.
///
/// Its keys are listed in keys.rs, "help", "the menu" and "are you sure": they're handled here, not
/// from that table, so change the rows with this.
pub fn overlay_key(overlay: Overlay, code: KeyCode, items: &[ActionDescriptor]) -> (Overlay, Option<Action>) {
    let pick_item = |i: usize| pick(items, i);
    match overlay {
        Overlay::None => (Overlay::None, None),
        // arrows scroll the help; any other key closes it
        Overlay::Help(top) => match code {
            KeyCode::Up => (Overlay::Help(top.saturating_sub(1)), None),
            KeyCode::Down => (Overlay::Help(top.saturating_add(1)), None),
            KeyCode::PageUp => (Overlay::Help(top.saturating_sub(10)), None),
            KeyCode::PageDown => (Overlay::Help(top.saturating_add(10)), None),
            KeyCode::Home => (Overlay::Help(0), None),
            // drawing stops it at the last page
            KeyCode::End => (Overlay::Help(usize::MAX / 2), None),
            _ => (Overlay::None, None),
        },
        Overlay::Menu(sel) => match code {
            KeyCode::Esc | KeyCode::Char('.' | 'q') | KeyCode::Backspace => (Overlay::None, None),
            c if super::listnav::is_move(c) => {
                let to = super::listnav::step(sel, items.len(), c).unwrap_or(sel);
                (Overlay::Menu(to), None)
            }
            KeyCode::Enter => pick_item(sel),
            KeyCode::Char(c) => match items.iter().position(|it| it.key == Some(c)) {
                Some(i) => pick_item(i),
                None => (overlay, None),
            },
            _ => (overlay, None),
        },
        // handled by apps_key / prompt_key
        Overlay::Apps { tab, sel } => (Overlay::Apps { tab, sel }, None),
        Overlay::Prompt(id) => (Overlay::Prompt(id), None),
        // handled by App::palette_key
        Overlay::Palette(sel) => (Overlay::Palette(sel), None),
        // handled by App::choose_key
        Overlay::Choose { id, sel } => (Overlay::Choose { id, sel }, None),
        // handled by App::logs_key / save_log_key
        Overlay::Logs { at, from } => (Overlay::Logs { at, from }, None),
        // handled by the listing itself (`App::listing_key`)
        Overlay::Listing { id, mode, sel } => (Overlay::Listing { id, mode, sel }, None),
        Overlay::SaveLog => (Overlay::SaveLog, None),
        Overlay::Search(i) => (Overlay::Search(i), None),
        Overlay::AppActions { tab, sel, at } => (Overlay::AppActions { tab, sel, at }, None),
        // handled by the menu itself (`App::link_menu_key`)
        Overlay::LinkMenu { sel, at } => (Overlay::LinkMenu { sel, at }, None),
        // handled by App::guide_key
        Overlay::Guide { tab, at } => (Overlay::Guide { tab, at }, None),
        // handled by App::list_key
        Overlay::List { sel } => (Overlay::List { sel }, None),
        // handled by App::options_key
        Overlay::Options(i) => (Overlay::Options(i), None),
        Overlay::Confirm { id, yes } => match code {
            KeyCode::Char('y' | 'Y') => (Overlay::None, Some(run(id))),
            KeyCode::Left | KeyCode::Right | KeyCode::Tab => (Overlay::Confirm { id, yes: !yes }, None),
            KeyCode::Enter if yes => (Overlay::None, Some(run(id))),
            // anything else, including Enter on "No", cancels
            _ => (Overlay::None, None),
        },
        // handled where it's typed (the PIN is `App::prompt`)
        Overlay::Pin => (Overlay::Pin, None),
        // handled by App::paste_key
        Overlay::Paste { yes } => (Overlay::Paste { yes }, None),
        Overlay::Ambilight { row, col } => (Overlay::Ambilight { row, col }, None),
        Overlay::AmbiColour { row, col } => (Overlay::AmbiColour { row, col }, None),
    }
}

/// Running action `id` with nothing typed.
pub fn run(id: &'static str) -> Action {
    Action::Run { id, args: Vec::new() }
}

/// What it takes to run, as usage text (`up|down|<level>`): its own, or
/// its command's.
pub fn usage_of(a: &ActionDescriptor) -> &'static str {
    if !a.args.is_empty() { a.args } else { a.cli.map_or("", |c| c.usage) }
}

/// Whether running `a` needs something typed first: text it asks for, or
/// arguments it can't do without (`<level>`, not `[next|off]`).
pub fn needs_input(a: &ActionDescriptor) -> bool {
    let usage = usage_of(a);
    matches!(a.params, Params::Text { .. }) || (!usage.is_empty() && !usage.starts_with('['))
}

/// What choosing an action does: ask for what it needs, ask first if it's
/// risky, or run it.
pub fn choose(a: &ActionDescriptor) -> (Overlay, Option<Action>) {
    if let tveee_core::actions::Run::List(_) = a.run {
        // all its rows, filtered as you type
        (Overlay::Listing { id: a.id, mode: 0, sel: 0 }, Some(Action::Listing { id: a.id, args: super::listing::listing_args(a, 0) }))
    } else if let Params::Choice(_) = a.params {
        (Overlay::Choose { id: a.id, sel: 0 }, None)
    } else if needs_input(a) {
        (Overlay::Prompt(a.id), None)
    } else if a.confirm.is_some() {
        (Overlay::Confirm { id: a.id, yes: false }, None)
    } else {
        (Overlay::None, Some(run(a.id)))
    }
}

/// What choosing menu item `i` does (see [`choose`]).
pub fn pick(items: &[ActionDescriptor], i: usize) -> (Overlay, Option<Action>) {
    match items.get(i) {
        // a menu key acts at once: a choice's default (next subtitles, ...)
        Some(a) if matches!(a.params, Params::Choice(_)) => (Overlay::None, Some(run(a.id))),
        Some(a) => choose(a),
        None => (Overlay::None, None),
    }
}

/// [`super::keys::help`] in rows of at most `w`: as it is when it fits;
/// else long rows wrapped under their text.
/// A line of the help, coloured so it reads at a glance: headings bold
/// cyan, keys yellow (the first column's, and a second column's: a short
/// key after three spaces and before two), asides in brackets dim.
#[cfg(test)]
pub(super) fn help_line(line: &str) -> Line<'static> {
    help_line_in(line, &mut 0)
}

/// Every line of the help, coloured: an aside carried on from one line to
/// the next while its bracket is open.
pub(super) fn help_styled(lines: &[String]) -> Vec<Line<'static>> {
    let mut open = 0;
    lines.iter().map(|l| help_line_in(l, &mut open)).collect()
}

/// [`help_line`], with `open` brackets still open from the lines before
/// (and as many after it, on return).
fn help_line_in(line: &str, open: &mut usize) -> Line<'static> {
    let c: Vec<char> = line.chars().collect();
    // a heading: " everywhere", " player mode"
    if c.first() == Some(&' ') && c.get(1).is_some_and(|x| *x != ' ') {
        *open = 0;
        return Line::from(Span::styled(line.to_string(), Style::new().fg(Color::Cyan).bold()));
    }
    #[derive(Clone, Copy, PartialEq)]
    enum Kind {
        Plain,
        Key,
        Aside,
    }
    let mut kind = vec![Kind::Plain; c.len()];
    // a key: from `at` to the next two spaces, if that's short and a
    // description follows it
    let key_at = |at: usize| -> Option<usize> {
        let end = (at..c.len().saturating_sub(1)).find(|&i| c[i] == ' ' && c[i + 1] == ' ')?;
        (end - at <= 9).then_some(end)
    };
    let mut i = 0;
    let mut depth = *open;
    while i < c.len() {
        let after_gap = i >= 3 && c[i - 3..i].iter().all(|x| *x == ' ') && c[i] != ' ';
        // the first column (from the 4th) or a later one
        if after_gap
            && depth == 0
            && (i == 3 || i > 12)
            && let Some(end) = key_at(i)
        {
            kind[i..end].fill(Kind::Key);
            i = end;
            continue;
        }
        if c[i] == '(' {
            depth += 1;
        }
        if depth > 0 {
            kind[i] = Kind::Aside;
        }
        if c[i] == ')' {
            depth = depth.saturating_sub(1);
        }
        i += 1;
    }
    *open = depth;
    let style = |k: Kind| match k {
        Kind::Plain => Style::new(),
        Kind::Key => Style::new().fg(Color::Yellow),
        Kind::Aside => Style::new().fg(Color::DarkGray),
    };
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut from = 0;
    for j in 1..=c.len() {
        if j == c.len() || kind[j] != kind[from] {
            spans.push(Span::styled(c[from..j].iter().collect::<String>(), style(kind[from])));
            from = j;
        }
    }
    Line::from(spans)
}

pub(super) fn help_lines(w: usize) -> Vec<String> {
    let text = super::keys::help();
    if text.lines().all(|l| l.chars().count() <= w) {
        return text.lines().map(str::to_string).collect();
    }
    let mut out = Vec::new();
    for row in text.lines() {
        // a key's row wraps under its description, the rest under themselves
        let lead = row.chars().take_while(|&x| x == ' ').count();
        let hang = if lead == 3 { 3 + super::keys::LABEL + 2 } else { lead };
        out.extend(super::drawing::wrap_keep(row, w, hang));
    }
    out
}

/// The plugins: each one's state (the options' Plugins tab), and every
/// plugin there is (installed again when one is turned on or off; None in
/// tests, where nothing is installed).
#[derive(Default)]
pub struct PluginsView {
    pub states: Vec<tveee_core::plugin::PluginState>,
    pub all: Option<fn() -> Vec<tveee_core::plugin::Plugin>>,
}

/// The options dialog's own state.
#[derive(Default)]
pub struct OptionsView {
    /// The tab shown: the options, or the plugins.
    pub plugins: bool,
    /// The keys are on the tab bar (↑ from the first row): ←/→ switch tabs
    /// there, and only there.
    pub on_tabs: bool,
}

impl App {
    /// The plugins its tab lets you change: the vendor ones (built-in ones
    /// are always on).
    pub(super) fn vendor_plugins(&self) -> Vec<&tveee_core::plugin::PluginState> {
        self.plugins.states.iter().filter(|p| p.source != tveee_core::plugin::Source::Builtin).collect()
    }

    /// Keys in the options dialog (see [`super::listnav`]): ↑/↓ choose,
    /// ←/→ set the row (off/on, or its first/second choice), Space/⏎ flip
    /// it, Tab the other tab; on the tab bar (↑ from the first row) ←/→
    /// switch tabs. Esc leaves the tab bar, else closes.
    ///
    /// Its keys are listed in keys.rs, "options": they're handled here, not
    /// from that table, so change the rows with this.
    pub(super) fn options_key(&mut self, i: usize, code: KeyCode) {
        let n = if self.options.plugins { self.vendor_plugins().len() } else { tveee_core::options::OPTIONS.len() }.max(1);
        let switch = |a: &mut Self| {
            a.options.plugins = !a.options.plugins;
            a.overlay = Overlay::Options(0);
        };
        if self.options.on_tabs {
            match code {
                KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::BackTab => switch(self),
                KeyCode::Down | KeyCode::Enter | KeyCode::Esc => {
                    self.options.on_tabs = false;
                    self.overlay = Overlay::Options(0);
                }
                KeyCode::Char(',' | 'q') => self.close_options(),
                _ => {}
            }
            return;
        }
        match code {
            KeyCode::Esc | KeyCode::Char(',' | 'q') | KeyCode::Backspace => self.close_options(),
            KeyCode::Tab | KeyCode::BackTab => switch(self),
            // up off the first row: the tab bar
            KeyCode::Up if i == 0 => self.options.on_tabs = true,
            c if super::listnav::is_move(c) => {
                let to = super::listnav::step(i, n, c).unwrap_or(i);
                self.overlay = Overlay::Options(to);
            }
            KeyCode::Left | KeyCode::Right => self.set_option_row(i, code == KeyCode::Right),
            KeyCode::Enter | KeyCode::Char(' ') => self.toggle_option(i),
            KeyCode::Char('a') if self.options.plugins => self.plugin_choice(i, None),
            _ => {}
        }
    }

    /// Close the options (off the tab bar for next time).
    fn close_options(&mut self) {
        self.options.on_tabs = false;
        self.overlay = Overlay::None;
    }

    /// Set row `i` on (its second choice) or off (its first), if it isn't.
    fn set_option_row(&mut self, i: usize, on: bool) {
        let now = if self.options.plugins {
            self.vendor_plugins().get(i).map(|p| self.plugin_ticked(p))
        } else {
            tveee_core::options::OPTIONS.get(i).map(|o| self.opt(o.name))
        };
        if now == Some(!on) {
            self.toggle_option(i);
        }
    }

    /// Whether vendor plugin `p` is ticked: its saved choice, else whether
    /// it's on now.
    pub(super) fn plugin_ticked(&self, p: &tveee_core::plugin::PluginState) -> bool {
        self.plugin_opt(p.name).unwrap_or(p.enabled)
    }

    /// Set option `name` (saved; a test's own options only changed here).
    pub(super) fn set_opt(&mut self, name: &str, on: bool) -> tveee_core::error::Result<()> {
        match &mut self.opts {
            Some(v) => {
                v.push((name.to_string(), on));
                Ok(())
            }
            None => tveee_core::options::set(name, on),
        }
    }

    /// Option `name` (see [`App::opts`]).
    pub(super) fn opt(&self, name: &str) -> bool {
        match &self.opts {
            None => tveee_core::options::get(name),
            Some(v) => {
                v.iter().rev().find(|(k, _)| k == name).map_or_else(|| tveee_core::options::OPTIONS.iter().any(|o| o.name == name && o.default), |(_, on)| *on)
            }
        }
    }

    /// The choice saved for vendor plugin `name` (see [`App::opts`]).
    pub(super) fn plugin_opt(&self, name: &str) -> Option<bool> {
        match &self.opts {
            None => tveee_core::options::plugin(name),
            Some(v) => v.iter().rev().find(|(k, _)| *k == format!("plugin.{name}")).map(|(_, on)| *on),
        }
    }

    /// Save vendor plugin row `i`'s choice (None: back to checking the TV).
    pub(super) fn plugin_choice(&mut self, i: usize, choice: Option<bool>) {
        let Some(p) = self.vendor_plugins().get(i).map(|p| p.name) else { return };
        let saved = match (&mut self.opts, choice) {
            // a test's own options: changed here, not saved
            (Some(v), Some(on)) => {
                v.push((format!("plugin.{p}"), on));
                Ok(())
            }
            (Some(v), None) => {
                v.retain(|(k, _)| *k != format!("plugin.{p}"));
                Ok(())
            }
            (None, _) => tveee_core::options::set_plugin(p, choice),
        };
        self.note = match saved {
            Ok(()) if choice.is_none() => format!("plugin {p}: auto (checked on the TV from tveee's next start)"),
            Ok(()) => format!("plugin {p}: {}", tveee_core::options::choice_word(choice)),
            Err(e) => format!("couldn't save it: {e}"),
        };
        self.overlay = Overlay::Options(i);
        // on or off: at once
        if let Some(on) = choice {
            self.replug(p, on);
        }
    }

    /// Turn plugin `name` on or off now: what the plugins bring installed
    /// again (apps, the app in front's provider, panels, actions), the
    /// menu and palette from them, and the TV read again, so nothing it
    /// filled in (Kodi's "paused") stays, nor waits for the next start.
    pub(super) fn replug(&mut self, name: &str, on: bool) {
        if let Some(s) = self.plugins.states.iter_mut().find(|s| s.name == name) {
            s.enabled = on;
            // the user's choice now, not what was found on the TV
            s.source = tveee_core::plugin::Source::Override;
        }
        let Some(all) = self.plugins.all.map(|f| f()) else { return };
        // the states lined up with every plugin (by name)
        let states: Vec<tveee_core::plugin::PluginState> = all
            .iter()
            .map(|p| {
                self.plugins.states.iter().find(|s| s.name == p.name).cloned().unwrap_or(tveee_core::plugin::PluginState {
                    name: p.name,
                    desc: p.desc,
                    enabled: false,
                    source: tveee_core::plugin::Source::Unknown,
                })
            })
            .collect();
        self.actions = super::palette::with_ui(tveee_core::plugin::install_enabled(&all, &states));
        self.menu = self.actions.iter().filter(|a| a.key.is_some()).copied().collect();
        let _ = self.engine.send(Action::Replugged);
    }

    /// Change row `i` of the tab shown: flip an option, or a vendor
    /// plugin's tick (saved as its choice).
    pub(super) fn toggle_option(&mut self, i: usize) {
        if self.options.plugins {
            let Some(on) = self.vendor_plugins().get(i).map(|p| self.plugin_ticked(p)) else { return };
            self.plugin_choice(i, Some(!on));
            return;
        }
        let Some(o) = tveee_core::options::OPTIONS.get(i) else { return };
        let on = !self.opt(o.name);
        let saved = self.set_opt(o.name, on);
        self.note = match saved {
            Ok(()) => format!("{}: {}", o.label, o.choices.map_or(if on { "on" } else { "off" }, |c| c[usize::from(on)])),
            Err(e) => format!("couldn't save the option: {e}"),
        };
        self.overlay = Overlay::Options(i);
        // what the refresh reads changed: a read now, so it shows at once
        // (load and memory back on weren't being read)
        if [tveee_core::options::SHOW_LOAD, tveee_core::options::LOW_BANDWIDTH].contains(&o.name) {
            let _ = self.engine.send(Action::Refresh);
        }
    }

    /// Open the search box on `pkg` (or the app in front).
    pub(super) fn open_search(&mut self, pkg: Option<String>) {
        let front = self.st.snap.as_ref().and_then(|s| s.focus.as_deref()).map(|f| f.split('/').next().unwrap_or(f).to_string());
        let first = pkg.or(front);
        self.search_targets = search_targets(first.as_deref(), self.st.searchable_list(), self.opt(tveee_core::options::SKIP_PLAYBACK_SEARCH));
        self.prompt.clear();
        self.overlay = Overlay::Search(0);
    }

    pub(super) fn draw_overlay(&mut self, f: &mut Frame) {
        // the commands over another pop-up: that first, under them
        if let (Overlay::Palette(_), Some(under)) = (self.overlay, self.palette.under) {
            let over = self.overlay;
            self.overlay = under;
            self.draw_one(f);
            self.overlay = over;
        }
        self.draw_one(f);
    }

    fn draw_one(&mut self, f: &mut Frame) {
        match self.overlay {
            Overlay::None => {}
            Overlay::Help(top) => self.draw_help(f, top),
            Overlay::Menu(sel) => self.draw_menu(f, sel),
            Overlay::Options(sel) => self.draw_options(f, sel),
            Overlay::Guide { tab, at } => self.draw_guide(f, tab, at),
            Overlay::List { sel } => self.draw_list(f, sel),
            Overlay::Apps { tab, sel } => self.draw_apps(f, tab, sel, false),
            Overlay::AppActions { tab, sel, at } => self.draw_app_actions(f, tab, sel, at),
            Overlay::LinkMenu { sel, at } => self.draw_link_menu(f, sel, at),
            Overlay::Search(at) => self.draw_search(f, at),
            Overlay::Prompt(id) => self.draw_prompt(f, id),
            Overlay::Palette(sel) => self.draw_palette(f, sel),
            Overlay::Choose { id, sel } => self.draw_choose(f, id, sel),
            Overlay::Logs { at, from } => self.draw_logs(f, at, from),
            Overlay::Listing { id, mode, sel } => self.draw_listing(f, id, mode, sel),
            Overlay::SaveLog => self.draw_save_log(f),
            // changed in the panel itself (its cursor): nothing over it
            Overlay::Ambilight { .. } => {}
            Overlay::AmbiColour { row, col } => self.draw_ambi_colour(f, row, col),
            Overlay::Pin => self.draw_pin(f),
            Overlay::Confirm { id, yes } => self.draw_confirm(f, id, yes),
            Overlay::Paste { yes } => self.draw_paste(f, yes),
        }
    }

    /// The keys, from row `top`: fitted to the terminal's width, and
    /// scrolling (↑/↓) when they don't all fit its height.
    pub(super) fn draw_help(&mut self, f: &mut Frame, top: usize) {
        let area = f.area();
        let w = usize::from(area.width.saturating_sub(4));
        let mut lines = help_lines(w);
        // wrapped to fit: the whole width (else a column of the screen's
        // own border shows beside it)
        if super::keys::help().lines().any(|l| l.chars().count() > w)
            && let Some(first) = lines.first_mut()
        {
            *first = format!("{first:<w$}");
        }
        let room = usize::from(area.height.saturating_sub(2)).max(1);
        let top = top.min(lines.len().saturating_sub(room));
        // remembered as shown, so ↑ moves at once from the end
        self.overlay = Overlay::Help(top);
        let (title, right) = if lines.len() > room {
            (" keys - any other key closes ", format!(" {}-{} of {} ", top + 1, (top + room).min(lines.len()), lines.len()))
        } else {
            (" keys - any key closes ", String::new())
        };
        let total = lines.len();
        let all = help_styled(&lines);
        // sized for every line, not the ones in view: it doesn't shrink as it scrolls
        let hint = SizeHint::of(&all);
        let text: Vec<Line> = all.into_iter().skip(top).take(room).collect();
        let r = popup_sized(f, title, &right, text, 0, Color::DarkGray, hint);
        let bar = scrollbar(f, Bar::Help, r.right().saturating_sub(1), r.y + 1, r.height.saturating_sub(2), total, top);
        self.hits.push((r, Hit::Popup));
        self.hits.extend(bar.map(|b| (b.area, Hit::Scrollbar(b))));
    }

    /// The choices of action `id` (`Params::Choice`), `sel` highlighted.
    pub(super) fn draw_choose(&mut self, f: &mut Frame, id: &'static str, sel: usize) {
        let Some(it) = tveee_core::actions::find(&self.actions, id) else { return };
        let Params::Choice(choices) = it.params else { return };
        let mut buf = LineBuf::default();
        for (i, (label, _)) in choices.iter().enumerate() {
            let line = Line::from(format!("  {label}  "));
            buf.push_hit(if i == sel { line.reversed() } else { line }, Hit::ChoiceItem(i));
        }
        let (_, hits) = buf.popup(f, &format!(" {} ", it.title), "", Color::Cyan);
        self.hits.extend(hits);
    }

    /// Keys in a list of choices: ↑/↓ choose, ⏎ runs it, Esc closes.
    ///
    /// Its keys are listed in keys.rs, "choices": they're handled here, not
    /// from that table, so change the rows with this.
    pub(super) fn choose_key(&mut self, id: &'static str, sel: usize, code: KeyCode, actions: &Handle) {
        let n = tveee_core::actions::find(&self.actions, id).map_or(0, |a| match a.params {
            Params::Choice(c) => c.len(),
            _ => 0,
        });
        match code {
            KeyCode::Esc => self.overlay = Overlay::None,
            c if super::listnav::is_move(c) => self.overlay = Overlay::Choose { id, sel: super::listnav::step(sel, n, c).unwrap_or(sel) },
            KeyCode::Enter => self.run_action_choice(id, sel, actions),
            _ => {}
        }
    }

    /// Run action `id` with its choice `i`.
    pub(super) fn run_action_choice(&mut self, id: &'static str, i: usize, actions: &Handle) {
        let Some(it) = tveee_core::actions::find(&self.actions, id) else { return };
        let Params::Choice(choices) = it.params else { return };
        let Some((label, arg)) = choices.get(i) else { return };
        self.note = format!("{label}...");
        let _ = actions.dispatch(id, vec![(*arg).to_string()]);
        self.overlay = Overlay::None;
    }

    pub(super) fn draw_menu(&mut self, f: &mut Frame, sel: usize) {
        let (text, items) = self.menu_lines(sel);
        let mut buf = LineBuf::default();
        for (line, item) in text.into_iter().zip(items.into_iter().chain(std::iter::repeat(None))) {
            match item {
                Some(i) => buf.push_hit(line, Hit::MenuItem(i)),
                None => _ = buf.push(line),
            }
        }
        let (_, hits) = buf.popup(f, " more ", "", Color::Cyan);
        self.hits.extend(hits);
    }

    /// The options dialog: a tab of options, and one of plugins.
    pub(super) fn draw_options(&mut self, f: &mut Frame, sel: usize) {
        let dim = Style::new().fg(Color::DarkGray);
        let tab = |name: &'static str, on: bool| {
            if on {
                Span::styled(format!(" {name} "), Style::new().fg(Color::Black).bg(Color::Blue).bold())
            } else {
                Span::styled(format!(" {name} "), Style::new().fg(Color::Gray))
            }
        };
        // on the tab bar: the tab chosen marked, no row highlighted
        let on_tabs = self.options.on_tabs;
        let sel = if on_tabs { usize::MAX } else { sel };
        let labels = [("Options", false), ("Plugins", true)];
        let mut tabs: Vec<Span> = labels.iter().flat_map(|(n, p)| [tab(n, *p == self.options.plugins), Span::raw(" ")]).collect();
        if on_tabs {
            tabs.push(Span::styled(" ←→ switch", dim));
            for t in tabs.iter_mut().filter(|t| t.style.bg == Some(Color::Blue)) {
                t.style = t.style.underlined();
            }
        }
        let head = vec![Line::from(tabs), Line::default()];
        // the rows between the tabs and the keys (they scroll), and which
        // body line each choosable row is on
        let (body, at, foot) = self.options_tab(self.options.plugins, sel);
        // sized for the bigger tab: switching doesn't shrink it
        let hint = [false, true]
            .into_iter()
            .map(|plugins| {
                let (b, _, ft) = self.options_tab(plugins, usize::MAX);
                SizeHint::of(head.iter().chain(&b).chain(&ft))
            })
            .fold(SizeHint::default(), SizeHint::max);
        // what fits: the tabs and keys stay; the rows scroll to keep the
        // chosen one in view
        let room = usize::from(f.area().height.saturating_sub(2)).saturating_sub(head.len() + foot.len()).max(3);
        let sel_line = at.get(sel).copied().unwrap_or(0);
        let start = sel_line.saturating_sub(room / 2).min(body.len().saturating_sub(room));
        let total = body.len();
        let shown = total.min(room);
        let foot_len = foot.len();
        let mut text = head.clone();
        text.extend(body.into_iter().skip(start).take(room));
        text.extend(foot);
        let r = popup_sized(f, " options ", "", text, foot_len, Color::Blue, hint);
        let top = r.y + 1 + u16::try_from(head.len()).unwrap_or(0);
        let bar = scrollbar(f, Bar::Options, r.right().saturating_sub(1), top, u16::try_from(shown).unwrap_or(0), total, start);
        // which choosable row each body line is (a dragged scrollbar picks by line)
        self.bars.rows = (0..total).map(|l| at.iter().position(|a| *a == l)).collect();
        // the rows in view, clickable where they are
        let rows: Vec<(usize, usize)> =
            at.iter().enumerate().filter(|(_, l)| (start..start + room).contains(*l)).map(|(i, l)| (i, head.len() + l - start)).collect();
        self.option_hits(r, &rows);
        self.hits.extend(bar.map(|b| (b.area, Hit::Scrollbar(b))));
    }

    /// The options dialog's rows for a tab (`plugins`: the plugins tab),
    /// with row `sel` highlighted: the lines that scroll, which of them each
    /// choosable row is, and the keys under them.
    fn options_tab(&self, plugins: bool, sel: usize) -> (Vec<Line<'static>>, Vec<usize>, Vec<Line<'static>>) {
        let dim = Style::new().fg(Color::DarkGray);
        // the names' column: as wide as the longest, on both tabs alike
        let w = tveee_core::options::OPTIONS
            .iter()
            .map(|o| o.label.chars().count())
            .chain(self.plugins.states.iter().map(|p| p.name.chars().count()))
            .max()
            .unwrap_or(0)
            .max(20);
        let mut body: Vec<Line> = Vec::new();
        let mut at: Vec<usize> = Vec::new();
        let foot: Vec<Line> = if plugins {
            let vendor: Vec<_> = self.vendor_plugins().into_iter().cloned().collect();
            body.push(Line::from(Span::styled(" vendor", dim)));
            for (i, p) in vendor.iter().enumerate() {
                let choice = self.plugin_opt(p.name);
                let ticked = self.plugin_ticked(p);
                let tick = if ticked { "[x]" } else { "[ ]" };
                let note = match choice {
                    None => "  (auto)".to_string(),
                    Some(on) if on != p.enabled => "  (from the next start)".to_string(),
                    Some(_) => String::new(),
                };
                let line = Line::from(vec![Span::raw(format!(" {tick} {:<w$}", p.name)), Span::styled(format!("  {}{note}", p.desc), dim)]);
                at.push(body.len());
                body.push(if i == sel { line.reversed() } else { line });
            }
            body.push(Line::default());
            body.push(Line::from(Span::styled(" built in (always on)", dim)));
            for p in self.plugins.states.iter().filter(|p| p.source == tveee_core::plugin::Source::Builtin) {
                body.push(Line::from(Span::styled(format!(" [x] {:<w$}  {}", p.name, p.desc), dim)));
            }
            vec![
                Line::default(),
                Line::from("space toggles  a: auto (found on the TV)  tab: options").fg(Color::DarkGray),
                Line::from("changes apply at once (auto: from the next start)").fg(Color::DarkGray),
            ]
        } else {
            for (i, o) in tveee_core::options::OPTIONS.iter().enumerate() {
                let on = self.opt(o.name);
                let line = match o.choices {
                    // a choice of two: both named, the one chosen standing out
                    Some([off, yes]) => {
                        let word = |w: &str, chosen: bool| {
                            if chosen { Span::styled(format!("‹{w}›"), Style::new().bold()) } else { Span::styled(format!(" {w} "), dim) }
                        };
                        Line::from(vec![
                            Span::raw(format!("     {:<w$}", o.label)),
                            word(off, !on),
                            Span::raw(" "),
                            word(yes, on),
                            Span::styled(format!("  {}", o.help), dim),
                        ])
                    }
                    None => {
                        let tick = if on { "[x]" } else { "[ ]" };
                        Line::from(vec![Span::raw(format!(" {tick} {:<w$}", o.label)), Span::styled(format!("  {}", o.help), dim)])
                    }
                };
                at.push(body.len());
                body.push(if i == sel { line.reversed() } else { line });
            }
            vec![Line::default(), Line::from("space toggles  tab: plugins  (saved in ~/.config/tveee/options.toml)").fg(Color::DarkGray)]
        };
        (body, at, foot)
    }

    /// The options dialog's clickable parts: its tabs, and its rows (each
    /// row's index and text line).
    fn option_hits(&mut self, r: ratatui::layout::Rect, rows: &[(usize, usize)]) {
        self.hits.push((r, Hit::Popup));
        let (opts, plugs) = (u16::try_from(" Options ".len()).unwrap_or(0), u16::try_from(" Plugins ".len()).unwrap_or(0));
        self.hits.push((ratatui::layout::Rect { x: r.x + 1, y: r.y + 1, width: opts, height: 1 }, Hit::OptionTab(false)));
        self.hits.push((ratatui::layout::Rect { x: r.x + 2 + opts, y: r.y + 1, width: plugs, height: 1 }, Hit::OptionTab(true)));
        for &(i, line) in rows {
            let y = r.y + 1 + u16::try_from(line).unwrap_or(0);
            self.hits.push((ratatui::layout::Rect { x: r.x + 1, y, width: r.width.saturating_sub(2), height: 1 }, Hit::OptionItem(i)));
        }
    }

    pub(super) fn draw_search(&mut self, f: &mut Frame, at: usize) {
        let field = 60usize;
        let n = self.prompt.chars().count();
        let shown: String = self.prompt.chars().skip(n.saturating_sub(field - 1)).collect();
        let target = self.search_targets.get(at);
        let app_name = target.map_or("(no app in front)".to_string(), |t| t.name.clone());
        let how = match target.map(|t| t.method) {
            Some("keys") => "no search of its own: tveee will press its search key and type (best effort)",
            Some("results link") => "opens its search results",
            Some(_) => "uses the app's own search",
            None => "",
        };
        let mut text = vec![
            Line::from(vec![
                Span::raw("Search in  "),
                Span::styled(format!(" {app_name} "), Style::new().fg(Color::Black).bg(Color::Cyan).bold()),
                Span::styled("   tab changes app", Style::new().fg(Color::DarkGray)),
            ]),
            Line::from(how).fg(if target.is_some_and(|t| t.method == "keys") { Color::Yellow } else { Color::DarkGray }),
            Line::default(),
            Line::from(vec![
                Span::styled(format!("{shown}█"), Style::new().fg(Color::White).bg(Color::DarkGray)),
                Span::styled(" ".repeat(field.saturating_sub(shown.chars().count() + 1)), Style::new().bg(Color::DarkGray)),
            ]),
            Line::default(),
        ];
        if self.st.searchable.is_none() {
            text.push(Line::from("(still checking which apps can search...)").italic());
        }
        text.push(Line::from("⏎ search   esc cancel   paste works   ctrl-u clears").fg(Color::DarkGray));
        let r = popup(f, " search ", text, Color::Cyan);
        self.hits.push((r, Hit::Popup));
    }

    pub(super) fn draw_prompt(&mut self, f: &mut Frame, id: &'static str) {
        let Some(it) = tveee_core::actions::find(&self.actions, id) else { return };
        // text it asks for, or the arguments it takes
        let (prompt, hint) = match it.params {
            Params::Text { prompt, hint } => (prompt.to_string(), hint),
            Params::None | Params::Choice(_) => (format!("{}:", it.title), usage_of(it)),
        };
        // a volume or a position: where it is now, and ←/→ to step it
        let now = match id {
            "media.volume" => self.st.snap.as_ref().and_then(|s| s.volume).map(|(v, max)| format!("{v}/{max}")),
            "media.seek" => self.progress_now().map(|p| match p.duration {
                Some(d) => format!("{} / {}", tveee_core::nowplaying::clock(p.position), tveee_core::nowplaying::clock(d)),
                None => tveee_core::nowplaying::clock(p.position),
            }),
            _ => None,
        };
        let stepped = prompt_step(id, KeyCode::Left).is_some();
        let prompt = match now {
            Some(n) => format!("{} (now {n}):", prompt.trim_end_matches(':')),
            None => prompt,
        };
        let hint = if stepped { format!("{hint}   ←/→ step it now") } else { hint.to_string() };
        let field = 60usize;
        // show the end of long input
        let shown: String = {
            let n = self.prompt.chars().count();
            self.prompt.chars().skip(n.saturating_sub(field - 1)).collect()
        };
        let text = vec![
            Line::from(prompt),
            Line::from(vec![
                Span::styled(format!("{shown}█"), Style::new().fg(Color::White).bg(Color::DarkGray)),
                Span::styled(" ".repeat(field.saturating_sub(shown.chars().count() + 1)), Style::new().bg(Color::DarkGray)),
            ]),
            Line::from(hint).fg(Color::DarkGray),
            Line::default(),
            Line::from(if it.args_optional() {
                "⏎ go (nothing typed is fine)   esc cancel   paste works   ctrl-u clears"
            } else {
                "⏎ go   esc cancel   paste works   ctrl-u clears"
            })
            .fg(Color::DarkGray),
        ];
        let r = popup(f, &format!(" {} ", it.title), text, Color::Yellow);
        self.hits.push((r, Hit::Popup));
    }

    /// The log's last lines, in most of the screen.
    pub(super) fn draw_pin(&mut self, f: &mut Frame) {
        let text = vec![
            Line::from("Type the PIN the TV is showing:"),
            Line::from(vec![
                Span::styled(format!("{}█", self.prompt), Style::new().fg(Color::White).bg(Color::DarkGray)),
                Span::styled(" ".repeat(8usize.saturating_sub(self.prompt.chars().count() + 1)), Style::new().bg(Color::DarkGray)),
            ]),
            Line::default(),
            Line::from("⏎ pair   esc cancel").fg(Color::DarkGray),
        ];
        let r = popup(f, " pair with the TV ", text, Color::Yellow);
        self.hits.push((r, Hit::Popup));
    }

    pub(super) fn draw_confirm(&mut self, f: &mut Frame, id: &'static str, yes: bool) {
        let Some(it) = tveee_core::actions::find(&self.actions, id) else { return };
        let mut buf = LineBuf::default();
        for l in it.confirm.unwrap_or("Are you sure?").lines() {
            buf.push(Line::from(l));
        }
        buf.push(Line::default());
        let pick = |label: &'static str, on: bool| {
            let st = if on { Style::new().fg(Color::Black).bg(Color::Red).bold() } else { Style::new().reversed() };
            Span::styled(format!(" {label} "), st)
        };
        let answers = buf.push(Line::from(vec![pick("No", !yes), Span::raw("   "), pick("Yes", yes)]));
        // " No " then 3 spaces then " Yes "
        buf.spot(answers, 0, 4, Hit::ConfirmNo);
        buf.spot(answers, 7, 5, Hit::ConfirmYes);
        buf.push(Line::from("y = yes   ←/→ choose   ⏎ confirm   any other key cancels").fg(Color::DarkGray));
        let (_, hits) = buf.popup(f, &format!(" {} ", it.title), "", Color::Red);
        self.hits.extend(hits);
    }

    /// "Type this on the TV?": the pasted text (as much as fits), and the answers.
    pub(super) fn draw_paste(&mut self, f: &mut Frame, yes: bool) {
        let mut buf = LineBuf::default();
        let n = self.pasted.chars().count();
        buf.push(Line::from(format!("Type {n} character{} on the TV?", if n == 1 { "" } else { "s" })));
        let shown: String = self.pasted.chars().take(60).collect();
        buf.push(Line::from(format!("\"{shown}{}\"", if n > 60 { "..." } else { "" })).fg(Color::Cyan));
        buf.push(Line::default());
        let pick = |label: &'static str, on: bool| {
            let st = if on { Style::new().fg(Color::Black).bg(Color::Green).bold() } else { Style::new().reversed() };
            Span::styled(format!(" {label} "), st)
        };
        let answers = buf.push(Line::from(vec![pick("No", !yes), Span::raw("   "), pick("Yes", yes)]));
        buf.spot(answers, 0, 4, Hit::ConfirmNo);
        buf.spot(answers, 7, 5, Hit::ConfirmYes);
        buf.push(Line::from("y/⏎ = type it   ←/→ choose   any other key cancels   (options: ask before pasting)").fg(Color::DarkGray));
        let (_, hits) = buf.popup(f, " paste ", "", Color::Green);
        self.hits.extend(hits);
    }

    /// Items grouped under their plugin, the highlighted one reversed; and for
    /// each line, the item it shows (None for headings).
    pub(super) fn menu_lines(&self, sel: usize) -> (Vec<Line<'static>>, Vec<Option<usize>>) {
        let (mut lines, mut items) = (Vec::new(), Vec::new());
        let mut group = "";
        for (i, it) in self.menu.iter().enumerate() {
            if it.category != group {
                group = it.category;
                lines.push(Line::from(group).bold());
                items.push(None);
            }
            let dots = if it.confirm.is_some() || it.params != Params::None { "..." } else { "" };
            let line = Line::from(format!("  {}  {}{dots}", it.key.unwrap_or(' '), it.title));
            lines.push(if i == sel { line.reversed() } else { line });
            items.push(Some(i));
        }
        lines.push(Line::default());
        lines.push(Line::from("or press its key").fg(Color::DarkGray));
        (lines, items)
    }
}
