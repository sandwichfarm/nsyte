//! Browser state and keyboard transitions. Only files can receive focus.
use std::collections::BTreeSet;
use std::sync::Arc;

use crossterm::event::KeyCode;
use zeroize::Zeroizing;

use super::screen::Size;
use crate::{Event, listing, ui};

#[derive(Clone, Debug)]
pub(super) struct File {
    pub path: String,
    pub hash: String,
    pub event: Arc<Event>,
    pub relays: Vec<String>,
    pub servers: Vec<String>,
    pub ignored: bool,
}

pub(super) type Row = ui::ListTreeItem;

pub(super) enum Mode {
    List,
    Detail,
    Filter,
    Confirm(String),
    AuthMenu,
    AuthInput {
        prompt: &'static str,
        value: Zeroizing<String>,
    },
}

pub(super) enum Action {
    Render,
    Back,
    Identity,
    Authenticate(Zeroizing<String>),
    Delete,
}

pub(super) struct State {
    pub files: Vec<File>,
    pub rows: Vec<Row>,
    pub focus: usize,
    pub selected: BTreeSet<String>,
    pub selected_only: bool,
    pub deleting: BTreeSet<String>,
    pub filter: String,
    pub mode: Mode,
    pub status: String,
    pub npub: String,
    pub site: String,
    pub multiple_sites: bool,
    pub relays: Vec<String>,
    pub servers: Vec<String>,
}

impl State {
    pub fn new(files: Vec<File>, npub: String, site: String, multiple_sites: bool) -> Self {
        let relays = files
            .iter()
            .flat_map(|f| f.relays.iter().cloned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut state = Self {
            files,
            rows: Vec::new(),
            focus: 0,
            selected: BTreeSet::new(),
            selected_only: false,
            deleting: BTreeSet::new(),
            filter: String::new(),
            mode: Mode::List,
            status: ui::gray("Loading server list..."),
            npub,
            site,
            multiple_sites,
            relays,
            servers: Vec::new(),
        };
        state.rebuild();
        state
    }

    pub fn current(&self) -> Option<&File> {
        self.rows
            .get(self.focus)
            .and_then(|row| row.index)
            .map(|i| &self.files[i])
    }

    pub fn page_start(&self, size: Size) -> usize {
        self.focus / size.page_size() * size.page_size()
    }

    pub fn targets(&self) -> Vec<&File> {
        if self.selected.is_empty() {
            return self.current().into_iter().collect();
        }
        self.files
            .iter()
            .filter(|file| self.selected.contains(&file.path))
            .collect()
    }

    pub fn rebuild(&mut self) {
        let mut indices = Vec::new();
        let mut paths = Vec::new();
        let needle = self.filter.to_lowercase();
        for (index, file) in self.files.iter().enumerate() {
            if self.selected_only
                && !self.selected.is_empty()
                && !self.selected.contains(&file.path)
            {
                continue;
            }
            if needle.is_empty()
                || file.path.to_lowercase().contains(&needle)
                || file.hash.to_lowercase().contains(&needle)
            {
                indices.push(index);
                paths.push(file.path.clone());
            }
        }
        self.rows = listing::browse_tree(&paths);
        for row in &mut self.rows {
            row.index = row.index.map(|i| indices[i]);
        }
        self.focus = self
            .first_file(self.focus)
            .or_else(|| self.rows.iter().rposition(|r| r.index.is_some()))
            .unwrap_or(0);
        if self.current().is_none() && matches!(self.mode, Mode::Detail | Mode::Confirm(_)) {
            self.mode = Mode::List;
        }
    }

    fn first_file(&self, from: usize) -> Option<usize> {
        (from..self.rows.len()).find(|&i| self.rows[i].index.is_some())
    }

    fn toggle(&mut self) {
        if let Some(path) = self.current().map(|f| f.path.clone()) {
            if !self.selected.remove(&path) {
                self.selected.insert(path);
            } else if self.selected_only {
                self.rebuild();
            }
        }
    }

    fn key_list(&mut self, key: KeyCode, size: Size) -> Action {
        use KeyCode::*;
        match key {
            Up => {
                if let Some(i) = self.rows[..self.focus]
                    .iter()
                    .rposition(|r| r.index.is_some())
                {
                    self.focus = i;
                }
            }
            Down => {
                if let Some(i) = self.first_file(self.focus + 1) {
                    self.focus = i;
                }
            }
            Left | PageUp => {
                let start = self.page_start(size);
                if let Some(prev) = self.rows[..start].iter().rposition(|r| r.index.is_some()) {
                    self.focus = self
                        .first_file(prev / size.page_size() * size.page_size())
                        .unwrap_or(prev);
                }
            }
            Right | PageDown => {
                if let Some(i) = self.first_file(self.page_start(size) + size.page_size()) {
                    self.focus = i;
                }
            }
            Home => self.focus = self.first_file(0).unwrap_or(0),
            End => self.focus = self.rows.len().saturating_sub(1),
            Char(' ') => self.toggle(),
            Char('s') => {
                self.selected_only = !self.selected_only;
                self.rebuild();
            }
            Char('a') => {
                self.selected.clear();
                self.rebuild();
            }
            Enter if self.current().is_some() => self.mode = Mode::Detail,
            Delete | Backspace if self.current().is_some() && self.deleting.is_empty() => {
                self.mode = Mode::Confirm(String::new());
            }
            Char('/') => {
                self.mode = Mode::Filter;
                self.filter.clear();
                self.rebuild();
            }
            Esc => {
                self.filter.clear();
                self.rebuild();
            }
            Char('q') => return Action::Back,
            Char('i') => return Action::Identity,
            _ => {}
        }
        Action::Render
    }

    pub fn key(&mut self, key: KeyCode, size: Size) -> Action {
        use KeyCode::*;
        match &mut self.mode {
            Mode::List => return self.key_list(key, size),
            Mode::Detail => self.mode = Mode::List,
            Mode::Filter => {
                match key {
                    Esc => {
                        self.mode = Mode::List;
                        self.filter.clear();
                    }
                    Enter => self.mode = Mode::List,
                    Backspace => {
                        self.filter.pop();
                    }
                    Char(c) if !c.is_control() => self.filter.push(c),
                    _ => return Action::Render,
                }
                self.rebuild();
            }
            Mode::Confirm(value) => match key {
                Esc => self.mode = Mode::List,
                Backspace => {
                    value.pop();
                }
                Char(c) if c.is_ascii_graphic() || c == ' ' => {
                    value.push(c);
                    if value.eq_ignore_ascii_case("yes") {
                        self.mode = Mode::List;
                        return Action::Delete;
                    }
                }
                _ => {}
            },
            Mode::AuthMenu => match key {
                Esc => {
                    self.mode = Mode::List;
                    self.status = ui::yellow("Authentication cancelled");
                }
                Char(choice @ ('1' | '2' | '3')) => {
                    let prompt = match choice {
                        '1' => "Enter hex private key:",
                        '2' => "Enter nsec:",
                        _ => "Enter nbunksec:",
                    };
                    self.mode = Mode::AuthInput {
                        prompt,
                        value: Zeroizing::new(String::new()),
                    };
                }
                _ => {}
            },
            Mode::AuthInput { value, .. } => match key {
                Esc => self.mode = Mode::AuthMenu,
                Enter if !value.is_empty() => {
                    let secret = std::mem::take(value);
                    self.mode = Mode::AuthMenu;
                    return Action::Authenticate(secret);
                }
                Backspace => {
                    value.pop();
                }
                Char(c) if c.is_ascii_graphic() => value.push(c),
                _ => {}
            },
        }
        Action::Render
    }
}
