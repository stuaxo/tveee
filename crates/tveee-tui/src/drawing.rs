//! Drawing the main screen: what's on, the footer's buttons, the system
//! panel, and pop-up helpers.

use super::*;
use ratatui::layout::Rect;

/// Height of the memory graph.
pub(super) const GRAPH_ROWS: u16 = 3;

/// Whether the screen (inside its border) is wide enough for a column on
/// the right for the panels.
pub fn is_wide(area: Rect) -> bool {
    area.width >= SIDE_FROM
}

/// What the main screen shows besides what's playing, each how tall it
/// wants to be (the Ambilight's depends on its width).
pub struct Wants<'a> {
    /// The remote's D-pad (remote mode).
    pub dpad: bool,
    pub preview: bool,
    pub ambilight: Option<&'a dyn Fn(u16) -> u16>,
    /// The system panel, and its height.
    pub system: Option<u16>,
}

/// Where everything on the main screen goes, worked out before anything is
/// drawn (and testable without drawing).
#[derive(Debug, Clone, PartialEq)]
pub struct MainLayout {
    /// The top line: load, memory, the quick keys.
    pub spine: Rect,
    /// What's playing (the card), what's left after the panels.
    pub body: Rect,
    /// The row(s) of keys.
    pub footer: Rect,
    /// The status line.
    pub status: Rect,
    /// A column on the right for the panels (else they go below the card).
    pub wide: bool,
    pub dpad: Option<Rect>,
    pub preview: Option<Rect>,
    pub ambilight: Option<Rect>,
    pub system: Option<Rect>,
}

/// Lay out the main screen in `area` (inside its border): a small screen
/// (no gap above the keys), `footer_rows` of keys, and the panels `wants`
/// asks for. Wide: a column on the right, top to bottom D-pad, preview,
/// Ambilight, system, each as tall as it wants while there's room. Narrow:
/// below the card, from the bottom up D-pad, preview, Ambilight, system,
/// each leaving the card at least 4 rows (a short D-pad shows its top rows).
pub fn main_layout(area: Rect, small: bool, footer_rows: u16, wants: &Wants) -> MainLayout {
    let [spine, body, _, footer, status] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(4),
        Constraint::Length(u16::from(!small)),
        Constraint::Length(footer_rows),
        Constraint::Length(1),
    ])
    .areas(area);
    let wide = is_wide(area);
    let mut out = MainLayout { spine, body, footer, status, wide, dpad: None, preview: None, ambilight: None, system: None };
    if wide {
        let w = (body.width * 2 / 5).clamp(44, 64);
        let [left, side] = Layout::horizontal([Constraint::Min(50), Constraint::Length(w)]).areas(body);
        out.body = left;
        let mut rest = side;
        let mut take = |want: u16| -> Option<Rect> {
            if rest.height < 3 {
                return None;
            }
            let h = want.min(rest.height);
            let [top, more] = Layout::vertical([Constraint::Length(h), Constraint::Min(0)]).areas(rest);
            rest = more;
            Some(top)
        };
        if wants.dpad {
            out.dpad = take(DPAD_ROWS);
        }
        if wants.preview {
            // about 16:9 in cells twice as tall as wide, and a border
            out.preview = take((side.width.saturating_sub(2) * 9 / 32 + 3).max(6));
        }
        if let Some(h) = wants.ambilight {
            out.ambilight = take(h(side.width));
        }
        if let Some(h) = wants.system {
            out.system = take(h);
        }
    } else {
        // (rows below what's playing, the rest above)
        let below = |body: Rect, want: u16| {
            let h = want.min(body.height.saturating_sub(4));
            let [top, panel] = Layout::vertical([Constraint::Min(4), Constraint::Length(h)]).areas(body);
            (panel, top)
        };
        let mut rest = body;
        // the remote, where the keys are (as many of its rows as fit)
        if wants.dpad && rest.height >= 4 + 4 {
            let (panel, top) = below(rest, DPAD_ROWS);
            out.dpad = Some(panel);
            rest = top;
        }
        if wants.preview {
            let (panel, top) = below(rest, (rest.height / 2).clamp(6, 14));
            out.preview = Some(panel);
            rest = top;
        }
        if let Some(h) = wants.ambilight {
            let (panel, top) = below(rest, h(rest.width));
            out.ambilight = Some(panel);
            rest = top;
        }
        if let Some(h) = wants.system {
            let (panel, top) = below(rest, h);
            out.system = Some(panel);
            rest = top;
        }
        out.body = rest;
    }
    out
}

/// Which pane a scrollbar scrolls.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Bar {
    Log,
    Listing,
    Help,
    List,
    Options,
}

/// A scrollbar as drawn: where, what it scrolls, its rows and the first
/// shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BarAt {
    pub of: Bar,
    pub area: ratatui::layout::Rect,
    pub total: usize,
    pub top: usize,
}

impl BarAt {
    /// The rows the first shown can be, at most.
    pub fn max_top(&self) -> usize {
        self.total.saturating_sub(usize::from(self.area.height))
    }
    /// Its thumb: from which cell, how many (as ratatui draws it, near enough).
    pub fn thumb(&self) -> (u16, u16) {
        let h = usize::from(self.area.height);
        if self.total == 0 || h == 0 {
            return (0, 0);
        }
        let len = (h * h).div_ceil(self.total).clamp(1, h);
        let max = self.max_top();
        let start = (self.top.min(max) * (h - len) + max / 2).checked_div(max).unwrap_or(0);
        (u16::try_from(start).unwrap_or(0), u16::try_from(len).unwrap_or(1))
    }
    /// The first row shown with the thumb's top at cell `cell` (from the bar's top).
    pub fn top_at(&self, cell: i32) -> usize {
        let (_, len) = self.thumb();
        let span = i32::from(self.area.height) - i32::from(len);
        if span <= 0 {
            return 0;
        }
        let max = self.max_top();
        let cell = cell.clamp(0, span);
        usize::try_from((i64::from(cell) * max as i64 + i64::from(span) / 2) / i64::from(span)).unwrap_or(0).min(max)
    }
}

/// The system panel's own state.
#[derive(Default)]
pub struct SystemView {
    /// Show it (memory, storage, ...): None until `i` is pressed (then shown
    /// when the screen is wide).
    pub shown: Option<bool>,
    /// The engine has been told it's showing (it reads the figures while it is).
    pub watching: bool,
    /// Paused (I): its figures as they were then, and the memory graph's;
    /// not read meanwhile.
    pub frozen: Option<(tveee_core::engine::Snapshot, Vec<u64>)>,
}

/// The scrollbars' state.
#[derive(Default)]
pub struct Bars {
    /// One being dragged (until the button's let go, the mouse is its): it,
    /// and where in its thumb it was grabbed.
    pub drag: Option<(BarAt, u16)>,
    /// Which item each row of the list pane or options is (None: a heading,
    /// a gap), as last drawn: a dragged scrollbar picks by row.
    pub rows: Vec<Option<usize>>,
}

/// Something on screen that responds to a click.
#[derive(Debug, Clone, PartialEq)]
pub enum Hit {
    /// One of an action's choices (in its list).
    ChoiceItem(usize),
    /// A scrollbar: dragged (or clicked) to scroll its pane.
    Scrollbar(BarAt),
    Input(Input),
    /// An option in the Ambilight dialog (row, option).
    AmbiOption(usize, usize),
    /// A colour in the picker (column, row).
    AmbiPick(usize, usize),
    /// The progress bar: clicking jumps there.
    Progress {
        x0: u16,
        width: u16,
    },
    /// The volume bar: clicking sets that level.
    Volume {
        x0: u16,
        width: u16,
    },
    MenuItem(usize),
    /// Row N of the launcher's current tab.
    AppItem(usize),
    AppTab(AppTab),
    /// Choice N in the launcher's actions pop-up.
    AppChoice(usize),
    /// A channel (by id) in the guide.
    GuideRow(u32),
    /// The star of a channel in the guide: never switches channel.
    GuideStar(u32),
    GuideTab(GuideTab),
    /// Option N in the options dialog.
    OptionItem(usize),
    /// The options dialog's tabs: its options (false), the plugins (true).
    OptionTab(bool),
    /// Part of the guide's details panel.
    Details(DetailsClick),
    /// A field of what's on that opens something.
    Open(nowplaying::Open),
    ConfirmYes,
    ConfirmNo,
    /// Inside a pop-up but on nothing in particular.
    Popup,
    /// The whole link's buttons: copy, open (worked out by where).
    UrlButtons,
    /// The row of things to do with what's playing (see `App::chips`);
    /// each has its own hit, this marks the row.
    Chips,
    /// Menu item N, from a button on the now-playing card.
    Chip(usize),
    /// Line N of the log (by its number).
    LogLine(usize),
    /// The log's play/pause button: follow the newest, or stop.
    LogFollow,
    /// Log tab N (see `App::log_tabs`).
    LogTab(usize),
    /// The top bar's logging toggle.
    Logging,
    /// Row N of a listing (of those the filter keeps).
    ListingRow(usize),
    /// Choice N of the link menu (open, copy).
    LinkChoice(usize),
    /// Item N of the list pane.
    ListRow(usize),
    /// Breadcrumb N of the list pane: back to that list.
    Crumb(usize),
}

/// Columns `s` takes.
fn width_of(s: &str) -> u16 {
    u16::try_from(Span::raw(s).width()).unwrap_or(u16::MAX)
}

/// The whole link's buttons, as drawn after the label.
const COPY_BUTTON: &str = "[copy y]";
const OPEN_BUTTON: &str = "[open ↗]";

/// `(c + 0.5) / width`: the fraction that puts a bar's marker on cell `c`.
pub fn bar_fraction(x: u16, x0: u16, width: u16) -> f64 {
    let c = f64::from(x.saturating_sub(x0).min(width.saturating_sub(1)));
    ((c + 0.5) / f64::from(width.max(1))).clamp(0.0, 1.0)
}

/// A clickable button in the footer: the key, what it does, and its effect.
pub(super) struct Button {
    pub(super) key: &'static str,
    pub(super) label: &'static str,
    pub(super) input: Input,
}

pub(super) const fn button(key: &'static str, label: &'static str, input: Input) -> Button {
    Button { key, label, input }
}

pub(super) fn buttons(mode: Mode, exact: bool, ambilight: bool) -> Vec<Button> {
    use Action::*;
    use Input::{Do, OpenMenu, Quit, ToggleHelp, ToggleMode};
    let mut b = match mode {
        Mode::Player => vec![
            button("space", "play/pause", Do(PlayPause)),
            // exact seeking (YouTube) vs fast-forward/rewind key presses
            button("←", if exact { "-10s" } else { "rw" }, Do(Seek(-10.0))),
            button("→", if exact { "+10s" } else { "ff" }, Do(Seek(10.0))),
            button("↑", "vol+", Do(Volume(1))),
            button("↓", "vol-", Do(Volume(-1))),
            button("m", "mute", Do(Mute)),
        ],
        // keys go to the TV: the rest are buttons to click (no key)
        Mode::Remote => {
            return vec![
                button("↑", "up", Do(Key(19))),
                button("↓", "down", Do(Key(20))),
                button("←", "left", Do(Key(21))),
                button("→", "right", Do(Key(22))),
                button("⏎", "ok", Do(Key(KEY_OK))),
                button("esc", "back", Do(Key(KEY_BACK))),
                button("⌫", "delete", Do(Key(KEY_DEL))),
                button("home", "home", Do(Key(KEY_HOME))),
                button("tab", "player mode", ToggleMode),
                button("^p", "cmds", Input::OpenPalette),
                button("^c", "quit", Quit),
                button("alt+m", "menu", Do(Key(82))),
                button("alt+i", "info", Do(Key(165))),
                button("alt+g", "guide", Do(Key(172))),
                button("F5-8", "colours", Do(Key(183))),
                button("", "play/pause", Do(PlayPause)),
                button("", "vol+", Do(Volume(1))),
                button("", "vol-", Do(Volume(-1))),
                button("", "tveee info", Input::ToggleInfo),
                button("", "ambilight", Input::ToggleAmbilight),
                button("", "preview", Input::TogglePreview),
                button("", "apps", Input::OpenApps),
                button("", "search", Input::OpenSearch),
                button("", "guide", Input::OpenGuide),
                button("", "options", Input::OpenOptions),
                button("", "more", OpenMenu),
                button("", "help", ToggleHelp),
            ];
        }
    };
    b.extend([
        button("⌫", "back", Do(Key(KEY_BACK))),
        button("h", "home", Do(Key(KEY_HOME))),
        button("tab", if mode == Mode::Player { "remote" } else { "player" }, ToggleMode),
        button("i", "info", Input::ToggleInfo),
        button("l", "ambilight", Input::ToggleAmbilight),
        button("v", "preview", Input::TogglePreview),
        button("a", "apps", Input::OpenApps),
        button("/", "search", Input::OpenSearch),
        button("g", "guide", Input::OpenGuide),
        button(",", "options", Input::OpenOptions),
        button(".", "more", OpenMenu),
        button(":", "cmds", Input::OpenPalette),
        button("?", "help", ToggleHelp),
        button("q", "quit", Quit),
    ]);
    if !ambilight {
        b.retain(|x| x.label != "ambilight");
    }
    b
}

/// What goes first when the keys don't fit one row, by label: the least
/// used first (they're all still keys, in the help and the palette).
const DROP_FIRST: &[&str] = &[
    // remote mode's click-only buttons
    "help",
    "more",
    "options",
    "guide",
    "search",
    "apps",
    "preview",
    "ambilight",
    "info",
    "vol-",
    "vol+",
    "play/pause",
    // then remote mode's keys, the obvious ones last
    "back",
    "home",
    "delete",
    "ok",
    "right",
    "left",
    "down",
    "up",
];

/// `bs` cut down to one row of `width`: the least used go first (see
/// [`DROP_FIRST`]); playback, the mode, commands, help and quit stay.
pub(super) fn one_row(mut bs: Vec<Button>, width: u16) -> Vec<Button> {
    let fits = |bs: &[Button]| flow(bs, width).iter().all(|(r, _)| *r == 0);
    // player mode's own order of going: the panels, then the rest
    let player_first = ["colours", "menu", "preview", "options", "info", "ambilight", "more", "back", "home", "search", "apps", "guide", "mute"];
    let order: Vec<&str> = player_first.iter().chain(DROP_FIRST).copied().collect();
    for label in order {
        if fits(&bs) {
            break;
        }
        // a click-only button (remote mode) before a key with the same name
        let at = bs.iter().rposition(|b| b.label == label && b.key.is_empty()).or_else(|| bs.iter().position(|b| b.label == label));
        if let Some(i) = at {
            bs.remove(i);
        }
    }
    bs
}

/// A button on the now-playing card: " key " and " what".
fn chip_width(key: &str, text: &str) -> u16 {
    // (no key, where keys go to the TV: just the words, as a button)
    if key.is_empty() {
        return u16::try_from(text.chars().count() + 2).unwrap_or(u16::MAX);
    }
    u16::try_from(key.chars().count() + 2 + text.chars().count() + 1).unwrap_or(u16::MAX)
}

/// A row of them, with two spaces between.
fn chips_width(chips: &[(String, String, Hit)]) -> usize {
    chips.iter().map(|(k, t, _)| usize::from(chip_width(k, t)) + 2).sum::<usize>().saturating_sub(2)
}

/// Whether asking for `a` changes how playback goes (pause, seek, stop, the
/// media keys): the bar's prediction holds until the next read.
pub(super) fn stops_prediction(a: &Action) -> bool {
    matches!(a, Action::PlayPause | Action::Seek(_) | Action::Jump(_) | Action::Key(85 | 86 | 89 | 90 | 126 | 127))
}

/// `p` moved on `secs` at its speed (paused: where it is), kept between the
/// start and the end.
pub(super) fn predict(mut p: tveee_core::devtools::Progress, secs: f64) -> tveee_core::devtools::Progress {
    if !p.paused {
        p.position += secs * p.rate;
        p.position = p.position.max(0.0);
        if let Some(d) = p.duration {
            p.position = p.position.min(d);
        }
    }
    p
}

/// From this wide (inside the border), the panels get a column of their
/// own on the right.
pub(super) const SIDE_FROM: u16 = 100;

/// The remote pad's height: five rows of keys, two of what the keyboard
/// does for them, and a border.
const DPAD_ROWS: u16 = 9;

/// A small pane (an editor split, a corner of the screen): one row of keys.
pub(super) fn compact(area: ratatui::layout::Rect) -> bool {
    area.width < 65 || area.height < 18
}

/// The keys a small pane keeps, short enough for one row: playback,
/// seeking, commands, help, quit (everything else is in the palette and
/// the help).
pub(super) fn compact_buttons(mode: Mode) -> Vec<Button> {
    use Action::*;
    match mode {
        Mode::Player => vec![
            button("space", "play", Input::Do(PlayPause)),
            // both arrows, one button saying what they do (bare arrows read
            // as orphans; two labelled ones leave no room for help): a click
            // skips forward
            button("←→", "seek", Input::Do(Seek(10.0))),
            // the other mode, findable at any width
            button("tab", "remote", Input::ToggleMode),
            // (the commands are on the top line already: [:] commands)
            button("?", "help", Input::ToggleHelp),
            button("q", "quit", Input::Quit),
        ],
        // typing goes to the TV: keys that aren't typing
        Mode::Remote => vec![button("tab", "player", Input::ToggleMode), button("^p", "cmds", Input::OpenPalette), button("^c", "quit", Input::Quit)],
    }
}

/// A key in a label: `[F]`, highlighted.
fn mnemonic(key: &str) -> Span<'static> {
    Span::styled(format!("[{key}]"), Style::new().fg(Color::Yellow).bold())
}

/// A label with its key in it: `[F]ree`. Where the keys aren't live (remote
/// mode sends them to the TV) it's the plain words, dim: still a click.
/// `word` is what the label reads as without the key (`Free`).
fn keyed(keys: bool, key: &str, before: &str, after: &str, word: &str) -> Vec<Span<'static>> {
    if keys {
        vec![Span::raw(before.to_string()), mnemonic(key), Span::raw(after.to_string())]
    } else {
        vec![Span::styled(word.to_string(), Style::new().fg(Color::DarkGray))]
    }
}

/// The TV's health and the quick keys, always at the top: load (and
/// whether it's rising), memory free (red when low) with [F]ree, the
/// panel (Ambilight) if there is one, and [:] commands. Each part is a
/// (text, what clicking it does).
pub(super) fn spine(system: Option<&tveee_core::builtin::info::System>, panel: Option<&str>, keys: bool) -> Vec<(Vec<Span<'static>>, Option<Input>)> {
    let dim = Style::new().fg(Color::DarkGray);
    let mut parts = Vec::new();
    if let Some((one, five, _)) = system.and_then(|s| s.load) {
        let trend = if one > five * 1.1 {
            "▲"
        } else if one < five * 0.9 {
            "▼"
        } else {
            " "
        };
        parts.push((vec![Span::styled("load ", dim), Span::raw(format!("{one:.2}{trend}"))], None));
    }
    let free = Input::Do(Action::Run { id: "apps.free", args: Vec::new() });
    match system.and_then(|s| s.mem) {
        Some(m) => {
            // under 150 MB the TV starts closing apps itself
            let low = m.available < 150 * 1024;
            let amount = Span::styled(tveee_core::builtin::info::size(m.available), if low { Style::new().fg(Color::Red).bold() } else { Style::new() });
            let mut spans = vec![amount, Span::raw(" ")];
            spans.extend(keyed(keys, "F", "", "ree", "Free"));
            parts.push((spans, Some(free)));
        }
        None => parts.push((keyed(keys, "F", "", "ree memory", "Free memory"), Some(free))),
    }
    if let Some(title) = panel {
        parts.push((keyed(keys, "l", "", &format!(" {title}"), title), Some(Input::ToggleAmbilight)));
    }
    parts.push((keyed(keys, ":", "", " commands", "commands"), Some(Input::OpenPalette)));
    parts
}

pub(super) fn button_width(b: &Button) -> u16 {
    // " key " + " label", or " label " for a button with no key
    let key = if b.key.is_empty() { 0 } else { Span::raw(b.key).width() + 2 };
    u16::try_from(key + Span::raw(b.label).width() + 1 + usize::from(b.key.is_empty())).unwrap_or(u16::MAX)
}

/// Lay buttons out left to right, wrapping at `width`: (row, x offset) of each.
pub(super) fn flow(bs: &[Button], width: u16) -> Vec<(u16, u16)> {
    const GAP: u16 = 2;
    let (mut row, mut x) = (0u16, 0u16);
    bs.iter()
        .map(|b| {
            let w = button_width(b);
            if x > 0 && x + w > width {
                (row, x) = (row + 1, 0);
            }
            let at = (row, x);
            x += w + GAP;
            at
        })
        .collect()
}

/// Break `s` into lines of at most `w` characters, at spaces.
pub(super) fn textwrap(s: &str, w: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in s.split_whitespace() {
        match out.last_mut() {
            Some(l) if l.chars().count() + 1 + word.chars().count() <= w => {
                l.push(' ');
                l.push_str(word);
            }
            _ => out.push(word.to_string()),
        }
    }
    out
}

/// Where the memory graph starts (MB): 0, unless memory has stayed well up
/// all along; then just under the lowest, so changes near the top show
/// instead of a solid block.
pub(super) fn graph_floor(used: &[u64], total: u64) -> u64 {
    let (Some(&lo), Some(&hi)) = (used.iter().min(), used.iter().max()) else { return 0 };
    if total == 0 || lo * 2 < total {
        return 0;
    }
    // room below the lowest: as much again as it moves, and a little more
    let floor = lo.saturating_sub((hi - lo) + total / 20);
    floor / 50 * 50
}

/// `line` in rows of at most `w` characters, broken at spaces where it can;
/// the rows after the first start with `hang` spaces. Unlike [`textwrap`]
/// the spacing inside a row is kept (lined-up columns stay lined up).
pub(super) fn wrap_keep(line: &str, w: usize, hang: usize) -> Vec<String> {
    let w = w.max(hang + 8);
    let mut out = Vec::new();
    let mut rest: Vec<char> = line.trim_end().chars().collect();
    while rest.len() > w {
        let start = if out.is_empty() { 1 } else { hang + 1 };
        let cut = (start..=w).rev().find(|&i| rest[i] == ' ').unwrap_or(w);
        out.push(rest[..cut].iter().collect::<String>().trim_end().to_string());
        let tail: String = rest[cut..].iter().collect();
        rest = format!("{}{}", " ".repeat(hang), tail.trim_start()).chars().collect();
    }
    out.push(rest.into_iter().collect());
    out
}

/// A bordered box centred over the screen, sized to its text. Returns where.
/// A scrollbar down column `x` from row `y`, `height` rows tall, beside
/// `height` of `total` rows shown from row `top` (on a pane's right border,
/// say); nothing when they all fit.
pub(super) fn scrollbar(f: &mut Frame, of: Bar, x: u16, y: u16, height: u16, total: usize, top: usize) -> Option<BarAt> {
    use ratatui::widgets::{Scrollbar, ScrollbarOrientation, ScrollbarState};
    let shown = usize::from(height);
    if total <= shown || height == 0 {
        return None;
    }
    let area = ratatui::layout::Rect { x, y, width: 1, height }.intersection(f.area());
    let max = total - shown;
    let mut state = ScrollbarState::new(max).position(top.min(max)).viewport_content_length(shown);
    let bar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
        .begin_symbol(None)
        .end_symbol(None)
        .track_symbol(Some("│"))
        .thumb_symbol("┃")
        .track_style(Style::new().fg(Color::DarkGray))
        .thumb_style(Style::new().fg(Color::Gray));
    f.render_stateful_widget(bar, area, &mut state);
    Some(BarAt { of, area, total, top: top.min(max) })
}

pub(super) fn popup(f: &mut Frame, title: &str, text: Vec<Line>, border: Color) -> ratatui::layout::Rect {
    popup_titled(f, title, "", text, border)
}

/// A pop-up's lines, and what's clickable in them, recorded as each line is
/// added: no row numbers worked out afterwards, so a line added above
/// moves what's below it, clicks and all.
#[derive(Default)]
pub struct LineBuf {
    lines: Vec<Line<'static>>,
    /// (line, from x, width (None: the whole line), what it is)
    spots: Vec<(usize, u16, Option<u16>, Hit)>,
}

impl LineBuf {
    /// Add a line; returns its number (for [`LineBuf::spot`]).
    pub fn push(&mut self, line: Line<'static>) -> usize {
        self.lines.push(line);
        self.lines.len() - 1
    }

    /// Add a line, all of it a click on `hit`.
    pub fn push_hit(&mut self, line: Line<'static>, hit: Hit) {
        let row = self.push(line);
        self.spots.push((row, 0, None, hit));
    }

    /// Part of line `row` (from `x`, `width` wide) is a click on `hit`.
    pub fn spot(&mut self, row: usize, x: u16, width: u16, hit: Hit) {
        self.spots.push((row, x, Some(width), hit));
    }

    /// How many lines so far.
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// Whether there are none yet.
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Draw it as a pop-up (`popup_titled`); returns where it went and
    /// what's clickable (the pop-up itself first, then each spot).
    pub fn popup(self, f: &mut Frame, title: &str, right: &str, border: Color) -> (ratatui::layout::Rect, Vec<(ratatui::layout::Rect, Hit)>) {
        let r = popup_titled(f, title, right, self.lines, border);
        let mut hits = vec![(r, Hit::Popup)];
        let inner_w = r.width.saturating_sub(2);
        for (row, x, w, hit) in self.spots {
            let y = r.y + 1 + u16::try_from(row).unwrap_or(u16::MAX);
            if y + 1 < r.bottom() {
                let width = w.unwrap_or(inner_w).min(inner_w.saturating_sub(x));
                hits.push((ratatui::layout::Rect { x: r.x + 1 + x, y, width, height: 1 }, hit));
            }
        }
        (r, hits)
    }
}

/// How big a pop-up wants to be inside its border, worked out from all it
/// could show (every row, every tab), not only what's in view: so it doesn't
/// shrink as it scrolls or changes tab. The screen still has the last word.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SizeHint {
    pub width: u16,
    pub height: u16,
}

impl SizeHint {
    /// As wide as the widest of `lines`, as tall as all of them.
    pub fn of<'a, 'b: 'a>(lines: impl IntoIterator<Item = &'a Line<'b>>) -> SizeHint {
        let (w, h) = lines.into_iter().fold((0, 0), |(w, h), l| (w.max(l.width()), h + 1));
        SizeHint { width: u16::try_from(w).unwrap_or(u16::MAX), height: u16::try_from(h).unwrap_or(u16::MAX) }
    }

    /// Room for both (tabs: the biggest of them).
    pub fn max(self, other: SizeHint) -> SizeHint {
        SizeHint { width: self.width.max(other.width), height: self.height.max(other.height) }
    }
}

/// [`popup`] with a second title at the top right (a position, a count).
pub(super) fn popup_titled(f: &mut Frame, title: &str, right: &str, text: Vec<Line>, border: Color) -> ratatui::layout::Rect {
    popup_sized(f, title, right, text, 0, border, SizeHint::default())
}

/// [`popup_titled`], at least as big as `hint` (as far as the screen
/// allows). Rows it adds go above the last `foot` lines (the keys), which
/// stay at the bottom.
pub(super) fn popup_sized(f: &mut Frame, title: &str, right: &str, mut text: Vec<Line>, foot: usize, border: Color, hint: SizeHint) -> ratatui::layout::Rect {
    let area = f.area();
    let fits = usize::from(area.height.saturating_sub(2));
    let wanted = usize::from(hint.height).min(fits);
    if text.len() < wanted {
        let at = text.len().saturating_sub(foot);
        text.splice(at..at, std::iter::repeat_n(Line::default(), wanted - text.len()));
    }
    let h = u16::try_from(text.len()).unwrap_or(u16::MAX).saturating_add(2);
    let widest = text.iter().map(Line::width).max().unwrap_or(0).max(title.chars().count() + right.chars().count() + 1).max(usize::from(hint.width));
    let w = u16::try_from(widest).unwrap_or(u16::MAX).saturating_add(4);
    let rect = ratatui::layout::Rect {
        x: area.x + area.width.saturating_sub(w) / 2,
        y: area.y + area.height.saturating_sub(h) / 2,
        width: w.min(area.width),
        height: h.min(area.height),
    };
    f.render_widget(ratatui::widgets::Clear, rect);
    f.render_widget(
        Paragraph::new(text)
            .block(Block::bordered().title(title.to_string()).title(Line::from(right.to_string()).right_aligned()).border_style(Style::new().fg(border))),
        rect,
    );
    rect
}

/// The top bar's logging toggle: the TV's log being logged (on), or kept
/// from before (off); a click switches.
pub(super) fn logging_toggle(on: bool) -> Line<'static> {
    let (tick, colour) = if on { ("[x]", Color::Green) } else { ("[ ]", Color::Gray) };
    Line::from(Span::styled(format!(" {tick} logging "), Style::new().fg(colour))).right_aligned()
}

/// How well messages get through to the TV, for the top border (left of
/// the mode's tag): `●●●` when they go first time, a bar less for each retry.
pub(super) fn signal_meter(s: tveee_core::signal::Signal) -> Line<'static> {
    use tveee_core::signal::Signal;
    let colour = match s {
        Signal::Strong => Color::Green,
        Signal::Fair => Color::Yellow,
        Signal::Weak => Color::LightRed,
        Signal::Dead => Color::Red,
    };
    Line::from(Span::styled(format!(" {} ", s.glyphs()), Style::new().fg(colour))).right_aligned()
}

impl App {
    pub(super) fn draw(&mut self, f: &mut Frame) {
        self.hits.clear();
        self.links.drawn.clear();
        // the system figures are read only while something shows them
        let wanted = self.info_shown() && self.system.frozen.is_none();
        if wanted != self.system.watching {
            let _ = self.engine.send(Action::WatchSystem(wanted));
            self.system.watching = wanted;
        }
        // top right, right to left: the mode's tag, the signal meter, and
        // (once the TV's log has been logged) the logging toggle
        let meter = self.opt(tveee_core::options::SHOW_SIGNAL).then(|| signal_meter(self.signal));
        let logging = self.logging().map(logging_toggle);
        let mut outer = Block::bordered().title(Line::from(format!(" tveee ui - {} ", self.ip)).bold());
        if let Some(l) = &logging {
            outer = outer.title(l.clone());
        }
        if let Some(m) = &meter {
            outer = outer.title(m.clone());
        }
        // remote mode shows all over: a thick magenta frame, and its tag says
        // what the keys do (short where the room is)
        let tag = match self.mode {
            Mode::Player => " player ".to_string(),
            Mode::Remote if f.area().width >= 90 => " REMOTE: keys go to the TV, tab: player ".to_string(),
            Mode::Remote => " REMOTE ".to_string(),
        };
        let remote = self.mode == Mode::Remote;
        let outer = outer
            .title(Line::from(tag.clone()).right_aligned().style(
                Style::new().fg(Color::Black).bg(if remote { Color::Magenta } else { Color::Cyan }).add_modifier(if remote {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                }),
            ))
            .border_type(if remote { BorderType::Thick } else { BorderType::Plain })
            .border_style(if remote { Style::new().fg(Color::Magenta) } else { Style::new().fg(Color::DarkGray) });
        let area = outer.inner(f.area());
        f.render_widget(outer, f.area());
        // the mode's tag (top right): a click switches mode
        let w = u16::try_from(tag.chars().count()).unwrap_or(0);
        let full = f.area();
        self.hits.push((ratatui::layout::Rect { x: full.right().saturating_sub(w + 1), y: full.y, width: w, height: 1 }, Hit::Input(Input::ToggleMode)));
        // the toggle: left of the tag and the meter, a border cell between each
        if let Some(l) = &logging {
            let width = |l: &Line| u16::try_from(l.width()).unwrap_or(0);
            let lw = width(l);
            let right = full.right().saturating_sub(1 + w + 1 + meter.as_ref().map_or(0, |m| width(m) + 1));
            if right >= full.x + lw {
                self.hits.push((ratatui::layout::Rect { x: right - lw, y: full.y, width: lw, height: 1 }, Hit::Logging));
            }
        }

        let small = compact(area);
        let bs = buttons(self.mode, self.st.snap.as_ref().is_some_and(|s| s.exact), self.panel_id().is_some());
        let bs = if small { compact_buttons(self.mode) } else { bs };
        // one row of keys at any width (the rest: the palette, help)
        let bs = one_row(bs, area.width);
        let places = flow(&bs, area.width);
        let rows = places.iter().map(|(r, _)| r + 1).max().unwrap_or(1);
        // where everything goes, worked out before anything's drawn
        self.wide = is_wide(area);
        let ambi = |w: u16| self.ambilight_height(w);
        let wants = Wants {
            dpad: self.mode == Mode::Remote,
            preview: self.preview.open,
            ambilight: (self.ambi.open && self.panel_id().is_some()).then_some(&ambi as &dyn Fn(u16) -> u16),
            system: self.info_shown().then(|| self.panel_height()),
        };
        let layout = main_layout(area, small, rows, &wants);
        let (top, body, footer, status) = (layout.spine, layout.body, layout.footer, layout.status);
        self.draw_spine(f, top);
        if let Some(r) = layout.dpad {
            self.draw_dpad(f, r);
        }
        if let Some(r) = layout.preview {
            self.draw_preview(f, r);
        }
        if let Some(r) = layout.ambilight {
            self.draw_ambilight(f, r);
        }
        if let Some(r) = layout.system {
            self.draw_panel(f, r);
        }
        self.draw_body(f, body);

        // footer: one clickable button per action
        for (b, (row, x)) in bs.iter().zip(places) {
            let rect = ratatui::layout::Rect { x: footer.x + x, y: footer.y + row, width: button_width(b), height: 1 };
            if rect.y >= footer.y + footer.height || rect.x + rect.width > footer.x + footer.width {
                continue;
            }
            let line = if b.key.is_empty() {
                // click only: a button of its own
                Line::from(Span::styled(format!(" {} ", b.label), Style::new().fg(Color::Black).bg(Color::DarkGray)))
            } else {
                Line::from(vec![
                    Span::styled(format!(" {} ", b.key), Style::new().fg(Color::Black).bg(Color::Gray)),
                    Span::styled(format!(" {}", b.label), Style::new().fg(Color::Gray)),
                ])
            };
            f.render_widget(Paragraph::new(line), rect);
            self.hits.push((rect, Hit::Input(b.input.clone())));
        }

        let line = match &self.st.error {
            Some(e) => Line::from(format!("! {e}")).style(Style::new().fg(Color::Red)),
            None if self.note.is_empty() && remote => Line::from(" REMOTE MODE: every key you press goes to the TV (tab: back to player mode) ")
                .style(Style::new().fg(Color::Black).bg(Color::Magenta).bold()),
            None => Line::from(self.note.clone()).style(Style::new().add_modifier(Modifier::ITALIC)),
        };
        f.render_widget(Paragraph::new(line), status);

        self.draw_overlay(f);
    }

    /// Whether the system panel shows: as `i` last left it, else when the
    /// screen is wide (there's a column for it) and there's something to
    /// show (not in standby, or before the first reading).
    pub(super) fn info_shown(&self) -> bool {
        let read = self.st.snap.as_ref().is_some_and(|s| s.system.mem.is_some() && !s.standby && !self.st.seeded);
        self.system.shown.unwrap_or(self.wide && read)
    }

    /// The remote's keys to click (remote mode, wide screens): the d-pad,
    /// back, home and delete, play/pause and volume and channels, the
    /// colour buttons, and the ones a keyboard has no key for, with what
    /// types them.
    pub(super) fn draw_dpad(&mut self, f: &mut Frame, area: ratatui::layout::Rect) {
        use super::keys::*;
        use Action::{Key, PlayPause, Volume};
        let block = Block::bordered()
            .border_type(BorderType::Thick)
            .title(" REMOTE: every key you press goes to the TV ")
            .title_style(Style::new().fg(Color::Black).bg(Color::Magenta).bold())
            .border_style(Style::new().fg(Color::Magenta));
        let inner = block.inner(area);
        f.render_widget(block, area);
        // the pad is 44 cells across: centred where there's more room
        let left = inner.width.saturating_sub(44) / 2;
        let inner = Rect { x: inner.x + left, width: inner.width - left, ..inner };
        // (row, column, label, what it does): columns of 7 cells
        let keys: [(u16, u16, &str, Action); 22] = [
            (0, 1, "  ↑  ", Key(19)),
            (1, 0, "  ←  ", Key(21)),
            (1, 1, " ok  ", Key(KEY_OK)),
            (1, 2, "  →  ", Key(22)),
            (2, 1, "  ↓  ", Key(20)),
            (0, 3, "back ", Key(KEY_BACK)),
            (1, 3, "home ", Key(KEY_HOME)),
            (2, 3, " del ", Key(KEY_DEL)),
            (0, 4, " ⏯   ", PlayPause),
            (1, 4, "vol+ ", Volume(1)),
            (2, 4, "vol- ", Volume(-1)),
            (0, 5, " ch+ ", Key(KEY_CHANNEL_UP)),
            (1, 5, " ch- ", Key(KEY_CHANNEL_DOWN)),
            (2, 5, "mute ", Key(KEY_MUTE)),
            (3, 4, "text ", Key(KEY_TELETEXT)),
            (3, 5, "subs ", Key(KEY_SUBTITLES)),
            (4, 0, "menu ", Key(KEY_MENU)),
            (4, 1, "info ", Key(KEY_INFO)),
            (4, 2, "guide", Key(KEY_GUIDE)),
            (4, 3, "  rw ", Key(KEY_REWIND)),
            (4, 4, "  ff ", Key(KEY_FAST_FORWARD)),
            (4, 5, "stop ", Key(KEY_STOP)),
        ];
        // the colour buttons (teletext), each its colour, its key on it
        let colours = [
            (0, "  F5 ", Color::Red, KEY_RED),
            (1, "  F6 ", Color::Green, KEY_GREEN),
            (2, "  F7 ", Color::Yellow, KEY_YELLOW),
            (3, "  F8 ", Color::Blue, KEY_BLUE),
        ];
        let all = keys
            .into_iter()
            .map(|(row, col, label, act)| (row, col, label, Color::Gray, act))
            .chain(colours.into_iter().map(|(col, label, bg, key)| (3, col, label, bg, Key(key))));
        for (row, col, label, bg, act) in all {
            let r = ratatui::layout::Rect { x: inner.x + 1 + col * 7, y: inner.y + row, width: 5, height: 1 };
            if r.right() > inner.right() || r.y >= inner.bottom() {
                continue;
            }
            let fg = if bg == Color::Blue || bg == Color::Red { Color::White } else { Color::Black };
            f.render_widget(Paragraph::new(Span::styled(label, Style::new().fg(fg).bg(bg))), r);
            self.hits.push((r, Hit::Input(Input::Do(act))));
        }
        // what the keyboard does for the buttons it has no key for
        let hint = Rect { x: inner.x + 1, y: inner.y + 5, width: inner.width.saturating_sub(2).min(43), height: 2 };
        let text = "alt+ m menu i info g guide s subs t text\np play x stop n mute -/= vol ↑↓ch ←→rw/ff";
        f.render_widget(Paragraph::new(text).style(Style::new().fg(Color::Magenta)), hint);
    }

    /// The top line ([`spine`]), each part clickable.
    pub(super) fn draw_spine(&mut self, f: &mut Frame, area: ratatui::layout::Rect) {
        // load and memory only when they're wanted (else they aren't read)
        let system = self.st.snap.as_ref().map(|s| &s.system).filter(|_| self.opt(tveee_core::options::SHOW_LOAD));
        let panel = self.panel_id().map(|_| self.panel_title());
        let mut x = area.x;
        let sep = Span::styled(" │ ", Style::new().fg(Color::DarkGray));
        for (i, (spans, hit)) in spine(system, panel, self.mode != Mode::Remote).into_iter().enumerate() {
            if i > 0 {
                f.render_widget(
                    Paragraph::new(Line::from(sep.clone())),
                    ratatui::layout::Rect { x, y: area.y, width: 3.min(area.right().saturating_sub(x)), height: 1 },
                );
                x += 3;
            }
            let line = Line::from(spans);
            let w = u16::try_from(line.width()).unwrap_or(u16::MAX);
            if x + w > area.right() {
                break;
            }
            let r = ratatui::layout::Rect { x, y: area.y, width: w, height: 1 };
            f.render_widget(Paragraph::new(line), r);
            if let Some(h) = hit {
                self.hits.push((r, Hit::Input(h)));
            }
            x += w;
        }
    }

    /// The what / title / progress / url / volume lines, each in its own rows so
    /// the bars' positions are known for clicks.
    pub(super) fn draw_body(&mut self, f: &mut Frame, body: ratatui::layout::Rect) {
        const LABEL: u16 = 9;
        let width = usize::from(body.width);
        let label = |l: &str| Span::styled(format!("{l:<9}"), Style::new().fg(Color::DarkGray));
        // (line, what clicking it does)
        let mut lines: Vec<(Line, Option<Hit>)> = Vec::new();
        // the link's rows: (line, text shown, where it goes), made terminal
        // hyperlinks once drawn
        let mut url_rows: Vec<(usize, String, String)> = Vec::new();
        let settling = self.settling_label();
        // what can be done with it, fitted to one row
        let mut chips = self.chips();
        while !chips.is_empty() && 9 + chips_width(&chips) > width {
            // the app's later actions go before guide and search
            let at = chips.iter().rposition(|(_, _, h)| matches!(h, Hit::Chip(_))).unwrap_or(chips.len() - 1);
            chips.remove(at);
        }
        match &self.st.snap {
            None => lines.push((Line::from("waiting for the TV...").italic(), None)),
            Some(s) => {
                match &s.activity {
                    // still settling: the action's label, not the half-way state
                    _ if settling.is_some() => {
                        let label_text = settling.clone().unwrap_or_default();
                        lines.push((Line::from(vec![label("what"), Span::raw(label_text).italic()]), None));
                    }
                    Some(a) => {
                        let mut what = vec![label("what"), Span::raw(a.what.clone()).bold()];
                        if self.st.seeded {
                            let when = self.st.seen_at.map_or_else(|| "last seen".to_string(), tveee_core::engine::last::ago);
                            what.push(Span::styled(format!("  ({when}; reading the TV...)"), Style::new().fg(Color::DarkGray).italic()));
                        }
                        lines.push((Line::from(what), None));
                        // fields that open something look like links
                        let field = |f: &nowplaying::Field| {
                            let v = Span::raw(f.value.clone());
                            let v = if f.open.is_some() { v.fg(Color::Cyan).underlined() } else { v };
                            (Line::from(vec![label(f.label), v]), f.open.map(Hit::Open))
                        };
                        lines.extend(a.fields.iter().filter(|f| f.place == nowplaying::Place::Top).map(field));
                        if let Some(t) = &a.title {
                            lines.push((Line::from(vec![label("title"), Span::raw(t.clone())]), None));
                        }
                        if let Some(p) = self.progress_now() {
                            // leave room for the label and " 1:02:03 / 1:02:03 (100%)"
                            let w = width.saturating_sub(9 + 26).max(10);
                            // jumping needs a video tveee can seek in (not live TV)
                            let hit = p.duration.filter(|_| s.exact).map(|_| Hit::Progress { x0: body.x + LABEL, width: u16::try_from(w).unwrap_or(u16::MAX) });
                            let bar_line = Line::from(vec![label("progress"), Span::styled(progress_bar(&p, w), Style::new().fg(Color::Cyan))]);
                            lines.push((bar_line, hit));
                        }
                        if let Some(u) = &a.url {
                            let u = links::clean(u);
                            let room = width.saturating_sub(9).max(10);
                            let style = Style::new().fg(Color::Cyan).underlined();
                            let toggle = Some(Hit::Input(Input::ToggleUrl));
                            if self.links.url_full {
                                for (i, row) in links::rows(&u, room).into_iter().enumerate() {
                                    let head = if i == 0 { label("url") } else { Span::raw(" ".repeat(9)) };
                                    url_rows.push((lines.len(), row.clone(), u.clone()));
                                    lines.push((Line::from(vec![head, Span::styled(row, style)]), toggle.clone()));
                                }
                                let button = Style::new().fg(Color::Black).bg(Color::Cyan);
                                url_rows.push((lines.len(), OPEN_BUTTON.to_string(), u.clone()));
                                lines.push((
                                    Line::from(vec![
                                        Span::raw(" ".repeat(9)),
                                        Span::styled(COPY_BUTTON, button),
                                        Span::raw(" "),
                                        Span::styled(OPEN_BUTTON, button),
                                        Span::styled("   u shortens it", Style::new().fg(Color::DarkGray)),
                                    ]),
                                    Some(Hit::UrlButtons),
                                ));
                            } else {
                                let short = links::shorten_middle(&u, room);
                                url_rows.push((lines.len(), short.clone(), u.clone()));
                                lines.push((Line::from(vec![label("url"), Span::styled(short, style)]), toggle));
                            }
                        }
                        lines.extend(a.fields.iter().filter(|f| f.place == nowplaying::Place::Bottom).map(field));
                        if !chips.is_empty() {
                            let mut spans = vec![label("do")];
                            for (i, (key, text, _)) in chips.iter().enumerate() {
                                if i > 0 {
                                    spans.push(Span::raw("  "));
                                }
                                if key.is_empty() {
                                    spans.push(Span::styled(format!(" {text} "), Style::new().fg(Color::Black).bg(Color::DarkGray)));
                                    continue;
                                }
                                spans.push(Span::styled(format!(" {key} "), Style::new().fg(Color::Black).bg(Color::Gray)));
                                spans.push(Span::styled(format!(" {text}"), Style::new().fg(Color::Gray)));
                            }
                            lines.push((Line::from(spans), Some(Hit::Chips)));
                        }
                    }
                    None => lines.push((Line::from("nothing playing that tveee recognises").italic(), None)),
                }
                if s.standby {
                    let how = if self.mode == Mode::Remote { "the TV is asleep: tab to player mode, then w wakes it" } else { "press w to wake the TV" };
                    lines.push((Line::from(how).fg(Color::Yellow), None));
                }
                lines.push((Line::default(), None));
                let vol_w = width.saturating_sub(9 + 8).clamp(10, 40);
                // this refresh's volume, else the last one: as it is while
                // recent, greyed once it's old; a grey empty bar before any
                let (known, stale) = volume_shown(s.volume, self.st.last_volume.map(|(v, at)| (v, at.elapsed())));
                let vol_hit = Some(Hit::Volume { x0: body.x + LABEL, width: u16::try_from(vol_w).unwrap_or(u16::MAX) });
                let (vol, hit) = match (known, stale, s.muted) {
                    (_, _, Some(true)) => (Span::styled("muted (click to unmute)", Style::new().fg(Color::Yellow)), Some(Hit::Input(Input::Do(Action::Mute)))),
                    (Some((v, max)), _, _) if max > 0 => {
                        (Span::styled(format!("{} {v}/{max}", bar(f64::from(v) / f64::from(max), vol_w)), Style::new().fg(Color::Green)), vol_hit)
                    }
                    (None, Some((v, max)), _) if max > 0 => {
                        (Span::styled(format!("{} {v}/{max}", bar(f64::from(v) / f64::from(max), vol_w)), Style::new().fg(Color::DarkGray)), vol_hit)
                    }
                    _ => (Span::styled(bar(0.0, vol_w), Style::new().fg(Color::DarkGray)), None),
                };
                lines.push((Line::from(vec![label("volume"), vol]), hit));
            }
        }
        let mut y = body.y;
        for (n, (line, hit)) in lines.into_iter().enumerate() {
            let para = Paragraph::new(line).wrap(Wrap { trim: false });
            let h = u16::try_from(para.line_count(body.width).max(1)).unwrap_or(1);
            if y + h > body.y + body.height {
                break;
            }
            let rect = ratatui::layout::Rect { x: body.x, y, width: body.width, height: h };
            f.render_widget(para, rect);
            for (_, text, url) in url_rows.iter().filter(|(i, _, _)| *i == n) {
                // the open button sits after the copy button
                let x = if text == OPEN_BUTTON { body.x + LABEL + width_of(COPY_BUTTON) + 1 } else { body.x + LABEL };
                self.links.drawn.push(links::Drawn { x, y, text: text.clone(), url: url.clone() });
            }
            if hit == Some(Hit::Chips) {
                let mut x = body.x + LABEL;
                for (key, text, h) in &chips {
                    let w = chip_width(key, text);
                    self.hits.push((ratatui::layout::Rect { x, y, width: w, height: 1 }, h.clone()));
                    x += w + 2;
                }
                y += h;
                continue;
            }
            if hit == Some(Hit::UrlButtons) {
                let copy_w = width_of(COPY_BUTTON);
                let copy = ratatui::layout::Rect { x: body.x + LABEL, y, width: copy_w, height: 1 };
                let open = ratatui::layout::Rect { x: copy.x + copy_w + 1, y, width: width_of(OPEN_BUTTON), height: 1 };
                self.hits.push((copy, Hit::Input(Input::CopyUrl)));
                self.hits.push((open, Hit::Input(Input::OpenUrl)));
                y += h;
                continue;
            }
            if let Some(hit) = hit {
                let r = match hit {
                    Hit::Progress { x0, width } | Hit::Volume { x0, width } => ratatui::layout::Rect { x: x0, y, width, height: 1 },
                    _ => rect,
                };
                self.hits.push((r, hit));
            }
            y += h;
        }
    }

    /// Where what's playing is now, as the bar shows it: as last read, moved
    /// on at its speed since (the "predict position" option), or held where
    /// it was after a pause or seek asked for here.
    pub(super) fn progress_now(&self) -> Option<tveee_core::devtools::Progress> {
        let mut p = self.st.snap.as_ref()?.activity.as_ref()?.progress?;
        if let Some(at) = self.frozen {
            p.position = at;
            return Some(p);
        }
        if !self.opt(tveee_core::options::PREDICT_POSITION) {
            return Some(p);
        }
        Some(predict(p, self.st.at.elapsed().as_secs_f64()))
    }

    /// Things to do with what's playing, as (key, what, click): the
    /// actions of the app in front (Kodi's subtitles and audio, ...; their
    /// key is in the menu, so ".k"), the guide on live TV, and search where
    /// tveee knows how. None in standby, or before the first reading.
    pub(super) fn chips(&self) -> Vec<(String, String, Hit)> {
        let Some(s) = self.st.snap.as_ref().filter(|s| !s.standby && !self.st.seeded) else { return Vec::new() };
        let pkg = s.focus.as_deref().map(|f| f.split('/').next().unwrap_or(f));
        let provider = pkg.and_then(tveee_core::provider::for_package);
        let live = s.kind.as_deref().is_some_and(|k| k.starts_with("live-tv"));
        let mut out = Vec::new();
        if live {
            out.push(("g".to_string(), "guide".to_string(), Hit::Input(Input::OpenGuide)));
        }
        if let Some(p) = provider {
            for (i, a) in self.menu.iter().enumerate() {
                if a.category != p.id() {
                    continue;
                }
                let Some(key) = a.key else { continue };
                // subtitles while music plays: no
                if a.media.is_some() && a.media != s.activity.as_ref().and_then(|x| x.media) {
                    continue;
                }
                let what = a.title.strip_prefix(&format!("{}: ", a.category)).unwrap_or(a.title);
                out.push((format!(".{key}"), what.to_string(), Hit::Chip(i)));
            }
        }
        // music playing in an app with a visualiser (Kodi)
        let music = s.activity.as_ref().and_then(|a| a.media) == Some("audio");
        if music && provider.and_then(|p| p.player()).is_some_and(tveee_core::provider::Player::has_visualiser) {
            out.push(("z".to_string(), "visualiser".to_string(), Hit::Input(Input::ToggleVisualiser)));
        }
        // apps that show lists tveee can read (Kodi's folders)
        if provider.and_then(|p| p.player()).is_some_and(tveee_core::provider::Player::has_list) {
            out.push(("t".to_string(), "list".to_string(), Hit::Input(Input::OpenList)));
        }
        if live || provider.is_some() {
            out.push(("/".to_string(), "search".to_string(), Hit::Input(Input::OpenSearch)));
        }
        // remote mode sends the keys to the TV: these are clicks only
        if self.mode == Mode::Remote {
            out.iter_mut().for_each(|(key, ..)| key.clear());
        }
        out
    }

    pub(super) fn panel_disks(&self) -> Vec<(&'static str, info::Disk)> {
        self.panel_snap().map_or_else(Vec::new, |s| info::interesting_disks(&s.system.disks).into_iter().map(|(l, d)| (l, d.clone())).collect())
    }

    pub(super) fn panel_height(&self) -> u16 {
        // power, app, memory text, graph (3), swap, disks..., load
        let disks = u16::try_from(self.panel_disks().len()).unwrap_or(0);
        2 + 1 + 1 + 1 + GRAPH_ROWS + 1 + disks + 1
    }

    /// The system panel: power, app, memory graph, swap, storage, load.
    /// What the system panel shows: as it was when paused (I), else now.
    pub(super) fn panel_snap(&self) -> Option<&tveee_core::engine::Snapshot> {
        self.system.frozen.as_ref().map(|(s, _)| s).or(self.st.snap.as_ref())
    }

    pub(super) fn draw_panel(&mut self, f: &mut Frame, area: ratatui::layout::Rect) {
        let title = if self.system.frozen.is_some() {
            let resume = if self.mode == Mode::Remote { " " } else { ", I resumes " };
            Line::from(vec![Span::raw(" system - "), Span::styled("paused", Style::new().fg(Color::Black).bg(Color::Yellow)), Span::raw(resume)])
        } else if self.mode == Mode::Remote {
            Line::from(" system ")
        } else {
            Line::from(" system - i hides, I pauses ")
        };
        // the title: a click pauses or resumes
        let tw = u16::try_from(title.width()).unwrap_or(0);
        self.hits
            .push((ratatui::layout::Rect { x: area.x + 1, y: area.y, width: tw.min(area.width.saturating_sub(2)), height: 1 }, Hit::Input(Input::PauseInfo)));
        let block = Block::bordered().title(title).border_style(Style::new().fg(Color::DarkGray));
        let inner = block.inner(area);
        f.render_widget(block, area);
        let Some(s) = self.panel_snap() else { return };
        let sys = &s.system;
        let label = |l: &str| Span::styled(format!("{l:<9}"), Style::new().fg(Color::DarkGray));
        let width = usize::from(inner.width);
        // in the side column (or a narrow pane): shorter bars and words
        let narrow = width < 60;
        let bar_w = if narrow { 6 } else { width.saturating_sub(9 + 34).clamp(10, 40) };
        let gauge = |frac: f64, text: String| {
            let hot = frac >= 0.9;
            let colour = if hot { Color::Red } else { Color::Green };
            vec![Span::styled(bar(frac, bar_w), Style::new().fg(colour)), Span::raw(format!(" {text}"))]
        };

        let mut rows: Vec<(Line, u16)> = Vec::new();
        let uptime = sys.uptime_secs.map_or(String::new(), |u| format!("   up {}", info::human_uptime(u)));
        rows.push((Line::from(vec![label("power"), Span::raw(format!("{}{uptime}", s.power.as_deref().unwrap_or("?")))]), 1));
        // the kind first: the window name is long and gets cut off
        let kind = s.kind.as_ref().map_or(String::new(), |k| format!("[{k}] "));
        rows.push((
            Line::from(vec![
                label("app"),
                Span::styled(kind, Style::new().fg(Color::Cyan)),
                // narrow: the package (the activity's name says little more)
                Span::raw(s.focus.as_deref().map_or("", |f| if narrow { f.split('/').next().unwrap_or(f) } else { f }).to_string()),
            ]),
            1,
        ));
        match sys.mem {
            Some(m) => {
                let mb = |k: u64| k / 1024;
                let text = if narrow {
                    format!("{}/{} MB used, {} MB free", mb(m.used()), mb(m.total), mb(m.available))
                } else {
                    format!("{} MB used of {} MB ({} MB available)", mb(m.used()), mb(m.total), mb(m.available))
                };
                rows.push((Line::from(vec![label("memory"), Span::raw(text)]), 1));
                rows.push((Line::default(), GRAPH_ROWS)); // the graph goes here
                let swap = if m.swap_total > 0 {
                    gauge(m.swap_used() as f64 / m.swap_total as f64, format!("{}/{} MB", mb(m.swap_used()), mb(m.swap_total)))
                } else {
                    vec![Span::raw("none")]
                };
                rows.push((Line::from([vec![label("swap")], swap].concat()), 1));
            }
            None => rows.push((Line::from(vec![label("memory"), Span::raw("unknown")]), 1)),
        }
        for (name, d) in self.panel_disks() {
            let frac = if d.total_kb > 0 { d.used_kb as f64 / d.total_kb as f64 } else { 0.0 };
            if narrow {
                // the disk's name as the label: "internal  ━━┃─ 3.5/3.6 GB, 101 MB free"
                let used = info::size(d.used_kb);
                let used = used.trim_end_matches(" GB").trim_end_matches(" MB");
                let text = format!("{used}/{}, {} free", info::size(d.total_kb), info::size(d.avail_kb));
                rows.push((Line::from([vec![label(name)], gauge(frac, text)].concat()), 1));
            } else {
                let text = info::disk_summary(name, &d);
                rows.push((Line::from([vec![label("storage")], gauge(frac, text)].concat()), 1));
            }
        }
        if let Some((a, b, c)) = sys.load {
            let cores = sys.cores.map_or(String::new(), |n| format!(" ({n} cores)"));
            rows.push((Line::from(vec![label("load"), Span::raw(format!("{a:.2} {b:.2} {c:.2}{cores}"))]), 1));
        }

        let mut y = inner.y;
        for (line, h) in rows {
            if y + h > inner.y + inner.height {
                break;
            }
            let rect = ratatui::layout::Rect { x: inner.x, y, width: inner.width, height: h };
            if h == GRAPH_ROWS {
                self.draw_mem_graph(f, rect, sys.mem.map_or(0, |m| m.total / 1024));
            } else {
                f.render_widget(Paragraph::new(line), rect);
            }
            y += h;
        }
    }

    /// Memory used over time, newest on the right, scaled to total RAM.
    pub(super) fn draw_mem_graph(&self, f: &mut Frame, rect: ratatui::layout::Rect, total_mb: u64) {
        let x = rect.x + 9;
        let w = rect.width.saturating_sub(9 + 1);
        let history = self.system.frozen.as_ref().map_or(&self.st.mem_history, |(_, h)| h);
        let n = usize::from(w).min(history.len());
        let recent = &history[history.len() - n..];
        let hot = recent.last().is_some_and(|u| total_mb > 0 && *u * 10 >= total_mb * 9);
        let floor = graph_floor(recent, total_mb);
        let shifted: Vec<u64> = recent.iter().map(|u| u.saturating_sub(floor)).collect();
        let graph = ratatui::widgets::Sparkline::default().data(&shifted).max(total_mb.saturating_sub(floor).max(1)).style(Style::new().fg(if hot {
            Color::Yellow
        } else {
            Color::Cyan
        }));
        f.render_widget(graph, ratatui::layout::Rect { x, y: rect.y, width: w, height: rect.height });
        // the scale on the left: top, bottom (when it isn't 0), how long
        let bottom = rect.height.saturating_sub(1);
        let last = format!("last {}s", recent.len());
        let notes = if floor > 0 && rect.height >= 3 {
            // the scale's ends at its ends, how long between
            vec![(0, format!("{total_mb} MB")), (bottom - 1, last), (bottom, format!("{floor} MB"))]
        } else {
            vec![(0, format!("{total_mb} MB")), (bottom, last)]
        };
        for (dy, note) in notes {
            f.render_widget(
                Paragraph::new(Line::from(note).fg(Color::DarkGray)),
                ratatui::layout::Rect { x: rect.x, y: rect.y + dy, width: 9.min(rect.width), height: 1 },
            );
        }
    }
}
