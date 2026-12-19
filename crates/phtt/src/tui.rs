//! The install screens: the Purdue Hackers glider, then two pick lists. Everything after that is
//! plain CLI output, so a piped or non-terminal run never reaches this module.

use std::io::IsTerminal;
use std::time::Duration;

use phtt_core::{Agent, Discovery};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState, Paragraph};
use ratatui::{DefaultTerminal, Frame};

use crate::cli::Backfill;

const ACCENT: Color = Color::Yellow;
/// The glider from the site's logo, as (column, row) cells of a 3x3 grid, in reveal order.
const GLIDER: [(u16, u16); 5] = [(1, 0), (1, 1), (2, 1), (2, 2), (0, 2)];
const CELL_W: u16 = 8;
const CELL_H: u16 = 4;

/// Whether the full-screen screens can run: a terminal on stdout and a way to read keys.
pub fn available() -> bool {
    std::io::stdout().is_terminal()
        && std::env::var("TERM").map_or(true, |t| t != "dumb")
        && (crate::setup::terminal_input().is_some())
}

fn open() -> Option<DefaultTerminal> {
    ratatui::try_init().ok()
}

fn next_key(wait: Duration) -> Option<(KeyCode, KeyModifiers)> {
    if !event::poll(wait).unwrap_or(false) {
        return None;
    }
    match event::read() {
        Ok(Event::Key(k)) if k.kind == KeyEventKind::Press => Some((k.code, k.modifiers)),
        _ => None,
    }
}

fn is_cancel(code: KeyCode, mods: KeyModifiers) -> bool {
    code == KeyCode::Esc || (code == KeyCode::Char('c') && mods.contains(KeyModifiers::CONTROL))
}

fn draw_glider(f: &mut Frame, shown: usize, tagline: &str) {
    let area = f.area();
    let art_w = CELL_W * 3;
    let art_h = CELL_H * 3;
    let [_, mid, _] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(art_h + 4),
        Constraint::Fill(1),
    ])
    .areas(area);
    let [art_row, text_row] =
        Layout::vertical([Constraint::Length(art_h), Constraint::Length(4)]).areas(mid);
    let x0 = art_row.x + art_row.width.saturating_sub(art_w) / 2;
    for &(col, row) in GLIDER.iter().take(shown) {
        let cell = Rect::new(
            x0 + col * CELL_W,
            art_row.y + row * CELL_H,
            CELL_W - 1,
            CELL_H - 1,
        );
        let cell = cell.intersection(area);
        let row = "█".repeat(cell.width as usize);
        let rows = vec![Line::from(row); cell.height as usize];
        f.render_widget(Paragraph::new(rows).style(Style::new().fg(ACCENT)), cell);
    }
    f.render_widget(
        Paragraph::new(vec![
            Line::raw(""),
            Line::from("Purdue Hackers".bold()),
            Line::from(tagline.to_string().dim()),
        ])
        .alignment(Alignment::Center),
        text_row,
    );
}

/// The glider builds up cell by cell, then holds for a moment. Any key skips it.
pub fn splash() {
    if !available() {
        return;
    }
    let Some(mut term) = open() else { return };
    for shown in 0..=GLIDER.len() {
        let _ = term.draw(|f| draw_glider(f, shown, "Token Tracker (Unofficial)"));
        if next_key(Duration::from_millis(170)).is_some() {
            break;
        }
    }
    let _ = next_key(Duration::from_millis(700));
    ratatui::restore();
}

pub struct Choice {
    pub label: String,
    pub note: String,
    pub on: bool,
}

/// A pick list. Space toggles when `multi`, Enter confirms; Esc or Ctrl-C returns None.
pub struct Picker<'a> {
    title: &'a str,
    hint: &'a str,
    multi: bool,
    pub items: Vec<Choice>,
    pub state: ListState,
}

impl<'a> Picker<'a> {
    pub fn new(title: &'a str, hint: &'a str, multi: bool, items: Vec<Choice>) -> Picker<'a> {
        let first = items.iter().position(|c| c.on).unwrap_or(0);
        Picker {
            title,
            hint,
            multi,
            items,
            state: ListState::default().with_selected(Some(first)),
        }
    }

    /// Returns true when the choice is confirmed.
    pub fn key(&mut self, code: KeyCode) -> bool {
        let last = self.items.len().saturating_sub(1);
        let at = self.state.selected().unwrap_or(0);
        match code {
            KeyCode::Down | KeyCode::Char('j') => self.state.select(Some((at + 1).min(last))),
            KeyCode::Up | KeyCode::Char('k') => self.state.select(Some(at.saturating_sub(1))),
            KeyCode::Char(' ') if self.multi => self.items[at].on = !self.items[at].on,
            KeyCode::Char('a') if self.multi => {
                let all = self.items.iter().all(|c| c.on);
                self.items.iter_mut().for_each(|c| c.on = !all);
            }
            KeyCode::Char(' ') | KeyCode::Enter if !self.multi => {
                self.items
                    .iter_mut()
                    .enumerate()
                    .for_each(|(i, c)| c.on = i == at);
                return true;
            }
            KeyCode::Enter => return true,
            _ => {}
        }
        false
    }

    fn draw(&mut self, f: &mut Frame) {
        let w = 64.min(f.area().width);
        let h = (self.items.len() as u16 + 6).min(f.area().height);
        let [area] = Layout::horizontal([Constraint::Length(w)])
            .flex(ratatui::layout::Flex::Center)
            .areas(f.area());
        let [area] = Layout::vertical([Constraint::Length(h)])
            .flex(ratatui::layout::Flex::Center)
            .areas(area);
        let [head, list, foot] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(2),
        ])
        .areas(area);
        f.render_widget(Paragraph::new(self.title.bold()), head);
        let multi = self.multi;
        let items = self.items.iter().map(|c| {
            let mark = match (multi, c.on) {
                (true, true) => "[x] ",
                (true, false) => "[ ] ",
                (false, true) => "(•) ",
                (false, false) => "( ) ",
            };
            let style = if c.on {
                Style::new().fg(ACCENT)
            } else {
                Style::new()
            };
            ListItem::new(Line::from(vec![
                Span::styled(format!("{mark}{:<16}", c.label), style),
                Span::styled(c.note.clone(), Style::new().dim()),
            ]))
        });
        f.render_stateful_widget(
            List::new(items)
                .highlight_symbol("› ")
                .highlight_style(Style::new().bold()),
            list,
            &mut self.state,
        );
        f.render_widget(
            Paragraph::new(Line::from(self.hint.to_string().dim())),
            foot,
        );
    }

    pub fn run(mut self) -> Option<Vec<Choice>> {
        let mut term = open()?;
        let done = loop {
            let _ = term.draw(|f| self.draw(f));
            let Some((code, mods)) = next_key(Duration::from_millis(250)) else {
                continue;
            };
            if is_cancel(code, mods) {
                break false;
            }
            if self.key(code) {
                break true;
            }
        };
        ratatui::restore();
        done.then_some(self.items)
    }
}

/// Pick the agents to collect from. None when cancelled or no terminal.
pub fn pick_sources(discoveries: &[Discovery], default: &[Agent]) -> Option<Vec<Agent>> {
    if !available() {
        return None;
    }
    let items = Agent::ALL
        .iter()
        .map(|&agent| {
            let found = discoveries.iter().find(|d| d.agent == agent);
            let note = match found {
                Some(d) if d.found() => format!("found, {} session files", d.session_files),
                _ => "not found".to_string(),
            };
            Choice {
                label: agent.display_name().to_string(),
                note,
                on: default.contains(&agent),
            }
        })
        .collect();
    let picker = Picker::new(
        "Which agents should phtt collect from?",
        "↑↓ move  space toggle  a all  enter ok  esc default",
        true,
        items,
    );
    let chosen = picker.run()?;
    Some(
        Agent::ALL
            .iter()
            .zip(chosen)
            .filter(|(_, c)| c.on)
            .map(|(a, _)| *a)
            .collect(),
    )
}

/// Pick how much existing history to import. None when cancelled or no terminal.
pub fn pick_backfill(default: Backfill) -> Option<Backfill> {
    if !available() {
        return None;
    }
    let options = [
        (Backfill::None, "Nothing", "start from now"),
        (Backfill::Days7, "Last 7 days", ""),
        (Backfill::Days30, "Last 30 days", "recommended"),
        (Backfill::All, "Everything", "can take a while"),
    ];
    let items = options
        .iter()
        .map(|(b, label, note)| Choice {
            label: label.to_string(),
            note: note.to_string(),
            on: *b == default,
        })
        .collect();
    let picker = Picker::new(
        "Import your existing usage history?",
        "↑↓ move  enter ok  esc default",
        false,
        items,
    );
    let chosen = picker.run()?;
    options
        .iter()
        .zip(chosen)
        .find(|(_, c)| c.on)
        .map(|((b, ..), _)| *b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picker(multi: bool) -> Picker<'static> {
        let items = ["a", "b", "c"]
            .iter()
            .map(|l| Choice {
                label: l.to_string(),
                note: String::new(),
                on: *l == "a",
            })
            .collect();
        Picker::new("t", "h", multi, items)
    }

    #[test]
    fn space_toggles_only_the_selected_row_in_a_multi_list() {
        let mut p = picker(true);
        p.key(KeyCode::Down);
        p.key(KeyCode::Char(' '));
        let on: Vec<bool> = p.items.iter().map(|c| c.on).collect();
        assert_eq!(on, [true, true, false]);
        assert!(p.key(KeyCode::Enter));
    }

    #[test]
    fn a_single_list_keeps_exactly_one_choice() {
        let mut p = picker(false);
        p.key(KeyCode::Down);
        p.key(KeyCode::Down);
        p.key(KeyCode::Down);
        assert!(p.key(KeyCode::Enter));
        let on: Vec<bool> = p.items.iter().map(|c| c.on).collect();
        assert_eq!(on, [false, false, true]);
    }

    #[test]
    fn a_toggles_everything_then_nothing() {
        let mut p = picker(true);
        p.key(KeyCode::Char('a'));
        assert!(p.items.iter().all(|c| c.on));
        p.key(KeyCode::Char('a'));
        assert!(p.items.iter().all(|c| !c.on));
    }
}
