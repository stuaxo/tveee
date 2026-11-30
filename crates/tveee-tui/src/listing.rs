//! A listing pop-up: what a listing action lists (NetTV apps, Kodi's
//! add-ons; [`tveee_core::actions::Run::List`]), all of it read once, and
//! filtered as you type with the rule the command line uses for its words
//! ([`tveee_core::actions::Row::matches`]). A listing with more than one
//! list (Kodi's installed and available) has them as tabs.

use super::*;
use tveee_core::actions::Row;

/// The listing pop-up's own state (what's open is `Overlay::Listing`).
#[derive(Default)]
pub struct ListingView {
    /// Only the rows with all these words (any case).
    pub filter: String,
}

/// The arguments listing `a` runs with to show list `mode` (its mode's
/// word; none for a listing of one list).
pub fn listing_args(a: &ActionDescriptor, mode: usize) -> Vec<String> {
    a.modes.get(mode).map(|m| vec![m.to_string()]).unwrap_or_default()
}

impl App {
    /// The listing's rows as read for list `mode` of `id`: Ok(None) while
    /// it's being read; Err why it couldn't be.
    fn listing_rows(&self, id: &'static str, mode: usize) -> std::result::Result<Option<(Vec<Row>, &'static str)>, String> {
        let Some(a) = tveee_core::actions::find(&self.actions, id) else { return Err(format!("no list '{id}' here")) };
        let args = listing_args(a, mode);
        match self.st.listing.as_deref() {
            Some(l) if l.id == id && l.args == args && !self.st.listing_loading => match &l.rows {
                Ok(rows) => Ok(Some((rows.clone(), l.what))),
                Err(e) => Err(e.clone()),
            },
            _ => Ok(None),
        }
    }

    /// The rows the filter keeps (none while it's being read).
    fn listing_kept(&self, id: &'static str, mode: usize) -> Vec<Row> {
        match self.listing_rows(id, mode) {
            Ok(Some((rows, _))) => rows.into_iter().filter(|r| r.matches(&self.listing.filter)).collect(),
            _ => Vec::new(),
        }
    }

    /// Keys in a listing: typing filters (⌫, ^U), the list keys move, ⏎
    /// copies the row, tab changes list, Esc clears the filter, then closes.
    ///
    /// Its keys are listed in keys.rs, "a list of things": they're handled
    /// here, not from that table, so change the rows with this.
    pub(super) fn listing_key(&mut self, id: &'static str, mode: usize, sel: usize, code: KeyCode, mods: KeyModifiers, actions: &Handle) {
        let n = self.listing_kept(id, mode).len();
        let here = |sel| Overlay::Listing { id, mode, sel };
        match code {
            KeyCode::Esc if !self.listing.filter.is_empty() => {
                self.listing.filter.clear();
                self.overlay = here(0);
            }
            KeyCode::Esc => self.overlay = Overlay::None,
            KeyCode::Enter => {
                if let Some(row) = self.listing_kept(id, mode).get(sel) {
                    self.note = links::copy_text(&row.text, "the row");
                }
            }
            KeyCode::Tab | KeyCode::BackTab => {
                let Some(a) = tveee_core::actions::find(&self.actions, id) else { return };
                let count = a.modes.len();
                if count > 1 {
                    let mode = if code == KeyCode::Tab { (mode + 1) % count } else { (mode + count - 1) % count };
                    let _ = actions.send(Action::Listing { id, args: listing_args(a, mode) });
                    self.overlay = Overlay::Listing { id, mode, sel: 0 };
                }
            }
            c if super::listnav::is_move(c) => self.overlay = here(super::listnav::step(sel, n, c).unwrap_or(sel)),
            KeyCode::Backspace => {
                self.listing.filter.pop();
                self.overlay = here(0);
            }
            KeyCode::Char('u') if mods.contains(KeyModifiers::CONTROL) => {
                self.listing.filter.clear();
                self.overlay = here(0);
            }
            KeyCode::Char(c) if !mods.contains(KeyModifiers::CONTROL) => {
                self.listing.filter.push(c);
                self.overlay = here(0);
            }
            _ => {}
        }
    }

    pub(super) fn draw_listing(&mut self, f: &mut Frame, id: &'static str, mode: usize, sel: usize) {
        let Some(a) = tveee_core::actions::find(&self.actions, id) else { return };
        let (title, modes) = (a.title, a.modes);
        let dim = Style::new().fg(Color::DarkGray);
        let mut head: Vec<Line> = Vec::new();
        // its lists, the one shown standing out
        if modes.len() > 1 {
            let tabs: Vec<Span> = modes
                .iter()
                .enumerate()
                .flat_map(|(i, m)| {
                    let tab = if i == mode {
                        Span::styled(format!(" {m} "), Style::new().fg(Color::Black).bg(Color::Cyan).bold())
                    } else {
                        Span::styled(format!(" {m} "), Style::new().fg(Color::Gray))
                    };
                    [tab, Span::raw(" ")]
                })
                .collect();
            head.push(Line::from(tabs));
        }
        let filter = &self.listing.filter;
        head.push(Line::from(vec![
            Span::raw("filter: "),
            Span::styled(format!("{filter}█"), Style::new().fg(Color::White).bg(Color::DarkGray)),
            Span::styled(if filter.is_empty() { "  type to filter" } else { "" }, dim),
        ]));
        head.push(Line::default());
        let tab = if modes.len() > 1 { "tab list  " } else { "" };
        let foot = vec![Line::default(), Line::from(format!("type to filter  ↑↓ move  ⏎ copy  {tab}esc clears, closes")).fg(Color::DarkGray)];
        // the rows, or why there are none
        let (all, kept, right): (Vec<Row>, Vec<Row>, String) = match self.listing_rows(id, mode) {
            Ok(Some((rows, what))) => {
                let kept: Vec<Row> = rows.iter().filter(|r| r.matches(filter)).cloned().collect();
                let right = format!(" {} of {} ", kept.len(), rows.len());
                if kept.is_empty() {
                    let why = if rows.is_empty() { format!("no {what}") } else { format!("no {what} match \"{}\"", filter.trim()) };
                    (rows, vec![Row::new(why, "")], right)
                } else {
                    (rows, kept, right)
                }
            }
            Ok(None) => (Vec::new(), vec![Row::new("reading it from the TV…", "")], String::new()),
            Err(e) => (Vec::new(), vec![Row::new(format!("couldn't read it: {e}"), "")], String::new()),
        };
        let real = self.listing_kept(id, mode).len();
        let sel = sel.min(real.saturating_sub(1));
        let room = usize::from(f.area().height.saturating_sub(2)).saturating_sub(head.len() + foot.len()).max(3);
        let start = sel.saturating_sub(room / 2).min(kept.len().saturating_sub(room));
        let mut text = head.clone();
        let mut row_hits = Vec::new();
        for (i, r) in kept.iter().enumerate().skip(start).take(room) {
            let line = Line::from(r.text.clone());
            if real > 0 {
                row_hits.push((text.len(), i));
                text.push(if i == sel { line.reversed() } else { line });
            } else {
                text.push(line.italic().fg(Color::DarkGray));
            }
        }
        // sized for every row, not those the filter keeps: it doesn't shrink as you type
        let rows_hint = SizeHint::of(all.iter().map(|r| Line::from(r.text.clone())).collect::<Vec<_>>().iter());
        let hint = SizeHint::of(head.iter().chain(&foot)).max(rows_hint);
        let hint = SizeHint { height: u16::try_from(head.len() + foot.len()).unwrap_or(0).saturating_add(rows_hint.height), ..hint };
        let foot_len = foot.len();
        text.extend(foot);
        let r = popup_sized(f, &format!(" {title} "), &right, text, foot_len, Color::Cyan, hint);
        let top = r.y + 1 + u16::try_from(head.len()).unwrap_or(0);
        let bar = scrollbar(f, Bar::Listing, r.right().saturating_sub(1), top, u16::try_from(kept.len().min(room)).unwrap_or(0), kept.len(), start);
        self.hits.push((r, Hit::Popup));
        self.hits.extend(bar.map(|b| (b.area, Hit::Scrollbar(b))));
        for (line, i) in row_hits {
            let y = r.y + 1 + u16::try_from(line).unwrap_or(0);
            if y + 1 < r.bottom() {
                self.hits.push((ratatui::layout::Rect { x: r.x + 1, y, width: r.width.saturating_sub(2), height: 1 }, Hit::ListingRow(i)));
            }
        }
    }
}
