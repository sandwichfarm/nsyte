//! Full-screen editor. Keep raw JSON in memory so invalid projects can be
//! repaired, including fields that would fail typed deserialization.
use std::{
    collections::HashSet,
    fs,
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use crossterm::{
    event::{self, KeyCode},
    terminal,
};
use nostr::{PublicKey, nips::nip19::FromBech32};
use serde_json::{Value, json};

use super::{prompt, validate, write_atomic};
use crate::{
    Exit, bunker, resolve,
    ui::{Logger, RawMode, TerminalGuard, cyan, green, red, yellow},
};

mod render;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Role {
    Field,
    Item(usize),
    AddItem,
    AddProperty,
}

#[derive(Clone)]
struct Field {
    key: String,
    // Use JSON pointers for mutations. Dots, brackets, slashes and tildes in
    // unexpected property names must not change a different field.
    pointer: String,
    role: Role,
}

impl Field {
    fn description(&self) -> Option<String> {
        match self.role {
            Role::Item(index) => return Some(format!("Item {}", index + 1)),
            Role::AddItem => return Some("Add a new item to this array".into()),
            Role::AddProperty => return Some("Add a new property to this object".into()),
            Role::Field => {}
        }
        let label = match self.key.rsplit('.').next()? {
            "bunkerPubkey" => "Nostr bunker public key for signing",
            "fallback" => "Fallback path for 404 errors",
            "id" => "Site identifier (empty string or null for root site)",
            "title" => "Site title",
            "description" => "Site description",
            "relays" => "List of Nostr relays to use",
            "servers" => "List of Blossom servers for file storage",
            _ => return None,
        };
        Some(label.to_owned())
    }

    fn editable(&self, value: &Value) -> bool {
        self.role != Role::Field || !value.is_object()
    }

    fn deletable(&self, value: &Value) -> bool {
        matches!(self.role, Role::Item(_))
            || (self.role == Role::Field
                && self.pointer.matches('/').count() > 1
                && self.editable(value))
    }
}

fn flatten(
    value: &Value,
    parent: &str,
    prefix: &str,
    expanded: &HashSet<String>,
    fields: &mut Vec<Field>,
) {
    match value {
        Value::Object(object) => {
            for (key, child) in object {
                let key_display = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                let pointer = format!("{parent}/{}", key.replace('~', "~0").replace('/', "~1"));
                fields.push(Field {
                    key: key_display.clone(),
                    pointer: pointer.clone(),
                    role: Role::Field,
                });
                if expanded.contains(&pointer) {
                    flatten(child, &pointer, &key_display, expanded, fields);
                }
            }
            if parent == "/profile" {
                fields.push(Field {
                    key: format!("{prefix}.+"),
                    pointer: parent.into(),
                    role: Role::AddProperty,
                });
            }
        }
        Value::Array(values) => {
            for (i, child) in values.iter().enumerate() {
                let key = format!("{prefix}[{i}]");
                let pointer = format!("{parent}/{i}");
                fields.push(Field {
                    key: key.clone(),
                    pointer: pointer.clone(),
                    role: Role::Item(i),
                });
                if expanded.contains(&pointer) {
                    flatten(child, &pointer, &key, expanded, fields);
                }
            }
            fields.push(Field {
                key: format!("{prefix}[+]"),
                pointer: parent.into(),
                role: Role::AddItem,
            });
        }
        _ => {}
    }
}

#[derive(PartialEq, Debug, Copy, Clone)]
enum Action {
    Continue,
    ChooseBunker,
    Prompt(Dialog),
    Quit,
}

#[derive(PartialEq, Debug, Copy, Clone)]
enum Dialog {
    AddItem,
    AddProperty,
    Delete,
    ConfirmQuit,
}

struct Picker {
    options: Vec<(String, Option<String>)>,
    selected: usize,
    manual: Option<String>,
}

impl Picker {
    fn new(keys: Vec<String>, current: &Value) -> Result<Self> {
        let selected = keys
            .iter()
            .position(|key| current.as_str() == Some(key))
            .unwrap_or_default();
        let mut options = Vec::new();
        for key in keys {
            options.push((resolve::npub(&key)?, Some(key)));
        }
        options.push(("Enter npub manually".to_owned(), None));
        Ok(Self {
            options,
            selected,
            manual: None,
        })
    }
}

struct Editor {
    path: PathBuf,
    config: Value,
    original: Value,
    fields: Vec<Field>,
    expanded: HashSet<String>,
    selected: usize,
    editing: Option<String>,
    picker: Option<Picker>,
    status: String,
    show_help: bool,
    changed: bool,
}

impl Editor {
    fn new(path: &Path, config: Value, valid: bool) -> Self {
        let mut fields = Vec::new();
        let expanded = HashSet::new();
        flatten(&config, "", "", &expanded, &mut fields);
        Self {
            path: path.into(),
            original: config.clone(),
            config,
            fields,
            expanded,
            selected: 0,
            editing: None,
            picker: None,
            show_help: false,
            changed: false,
            status: if valid {
                green("Configuration loaded")
            } else {
                yellow("Configuration has validation errors")
            },
        }
    }

    fn refresh(&mut self) {
        self.fields.clear();
        flatten(&self.config, "", "", &self.expanded, &mut self.fields);
        self.selected = self.selected.min(self.fields.len().saturating_sub(1));
    }

    fn current(&self) -> &Value {
        self.config
            .pointer(&self.fields[self.selected].pointer)
            .unwrap()
    }

    fn updated(&mut self, message: &str) {
        self.refresh();
        self.status = green(message);
        self.changed = true;
    }

    fn replace(&mut self, value: Value, message: &str) {
        let pointer = &self.fields[self.selected].pointer;
        *self.config.pointer_mut(pointer).unwrap() = value;
        self.updated(message);
    }

    fn save(&mut self) -> bool {
        if !self.changed {
            self.status = yellow("No changes to save");
            return true;
        }
        let issues = validate(&self.config);
        if !issues.is_empty() {
            let messages: Vec<_> = issues.iter().map(|e| e.message.as_str()).collect();
            self.status = red(format!("Validation failed: {}", messages.join(", ")));
            return false;
        }
        let result = serde_json::to_vec_pretty(&self.config)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| write_atomic(&self.path, &bytes));
        if let Err(error) = result {
            self.status = red(format!("Save failed: {error}"));
            return false;
        }
        self.original = self.config.clone();
        self.changed = false;
        self.status = green("Configuration saved successfully");
        true
    }

    fn enter(&mut self) -> Action {
        let Some(field) = self.fields.get(self.selected) else {
            return Action::Continue;
        };
        match field.role {
            Role::AddItem => return Action::Prompt(Dialog::AddItem),
            Role::AddProperty => return Action::Prompt(Dialog::AddProperty),
            _ => {}
        }
        let value = self.current();
        if value.is_array() || value.is_object() {
            let label = if value.is_array() { "Array" } else { "Object" };
            let state = if self.expanded.remove(&field.pointer) {
                "collapsed"
            } else {
                self.expanded.insert(field.pointer.clone());
                "expanded"
            };
            self.status = cyan(format!("{label} {state}"));
            self.refresh();
        } else if field.pointer == "/bunkerPubkey" {
            return Action::ChooseBunker;
        } else {
            // The input starts empty for false and zero, but their display
            // and deletion confirmation still show the actual value.
            self.editing = Some(if value == false || value.as_f64() == Some(0.0) {
                String::new()
            } else {
                as_text(value)
            });
            self.status = cyan(format!("Editing {}", field.key));
        }
        Action::Continue
    }

    fn finish_edit(&mut self, value: &str) -> Result<()> {
        let field = &self.fields[self.selected];
        let value = if field.pointer.starts_with("/relays/") {
            Value::String(resolve::normalize_relay(value)?)
        } else if self.current().is_number() {
            number(value)?
        } else if self.current().is_boolean() {
            Value::Bool(value.eq_ignore_ascii_case("true"))
        } else {
            Value::String(value.to_owned())
        };
        self.replace(value, "Value updated");
        Ok(())
    }

    fn edit(&mut self, key: KeyCode) {
        let mut input = self.editing.take().unwrap();
        match key {
            KeyCode::Esc => {
                self.status = yellow("Edit cancelled");
                return;
            }
            KeyCode::Enter => match self.finish_edit(&input) {
                Ok(()) => return,
                Err(error) => self.status = red(error.to_string()),
            },
            _ => edit_text(&mut input, key),
        }
        self.editing = Some(input);
    }

    fn start_picker(&mut self, keys: Result<Vec<String>>) {
        match keys.and_then(|keys| Picker::new(keys, self.current())) {
            Ok(picker) => {
                self.picker = Some(picker);
                self.status = cyan("Select a bunker");
            }
            Err(_) => self.status = red("Failed to load bunkers"),
        }
    }

    fn pick(&mut self, key: KeyCode) {
        let mut picker = self.picker.take().unwrap();
        if let Some(input) = &mut picker.manual {
            match key {
                KeyCode::Esc => picker.manual = None,
                KeyCode::Enter => match PublicKey::from_bech32(input) {
                    Ok(key) => {
                        self.replace(key.to_hex().into(), "Bunker pubkey updated");
                        return;
                    }
                    Err(_) => self.status = red("Invalid npub format"),
                },
                _ => edit_text(input, key),
            }
        } else {
            match key {
                KeyCode::Up => picker.selected = picker.selected.saturating_sub(1),
                KeyCode::Down => {
                    picker.selected = (picker.selected + 1).min(picker.options.len() - 1)
                }
                KeyCode::Esc => {
                    self.status = yellow("Bunker selection cancelled");
                    return;
                }
                KeyCode::Enter => {
                    if let Some(key) = &picker.options[picker.selected].1 {
                        self.replace(key.clone().into(), "Bunker pubkey updated");
                        return;
                    }
                    picker.manual = Some(String::new());
                }
                _ => {}
            }
        }
        self.picker = Some(picker);
    }

    fn add_item(&mut self, text: &str) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        let pointer = &self.fields[self.selected].pointer;
        let item = match pointer.as_str() {
            "/relays" => Value::String(resolve::normalize_relay(text)?),
            "/appHandler/kinds" => number(text)?,
            "/appHandler/platforms/web/patterns" => json!({"url": text}),
            _ => Value::String(text.to_owned()),
        };
        self.config
            .pointer_mut(pointer)
            .unwrap()
            .as_array_mut()
            .unwrap()
            .push(item);
        self.updated("Item added");
        Ok(())
    }

    fn add_property(&mut self, name: &str, value: String) {
        let pointer = &self.fields[self.selected].pointer;
        self.config.pointer_mut(pointer).unwrap()[name] = Value::String(value);
        self.updated("Property added");
    }

    fn delete(&mut self) {
        let field = &self.fields[self.selected];
        let (parent, name) = field.pointer.rsplit_once('/').unwrap();
        let target = self.config.pointer_mut(parent).unwrap();
        if let Role::Item(index) = field.role {
            target.as_array_mut().unwrap().remove(index);
            self.updated("Item deleted");
        } else {
            let name = name.replace("~1", "/").replace("~0", "~");
            target.as_object_mut().unwrap().shift_remove(&name);
            self.updated("Property deleted");
        }
    }

    fn handle(&mut self, key: KeyCode) -> Action {
        if self.picker.is_some() {
            self.pick(key);
        } else if self.editing.is_some() {
            self.edit(key);
        } else {
            match key {
                KeyCode::Up => self.selected = self.selected.saturating_sub(1),
                KeyCode::Down => {
                    self.selected = (self.selected + 1).min(self.fields.len().saturating_sub(1))
                }
                KeyCode::Enter => return self.enter(),
                KeyCode::Char('s') => {
                    self.save();
                }
                KeyCode::Char('r') if self.changed => {
                    self.config = self.original.clone();
                    self.expanded.clear();
                    self.refresh();
                    self.changed = false;
                    self.status = yellow("Configuration reset to original");
                }
                KeyCode::Char('h') => self.show_help = !self.show_help,
                KeyCode::Delete | KeyCode::Backspace => {
                    if let Some(field) = self.fields.get(self.selected)
                        && field.deletable(self.current())
                    {
                        return Action::Prompt(Dialog::Delete);
                    }
                }
                KeyCode::Esc if !self.expanded.is_empty() => {
                    self.expanded.clear();
                    self.refresh();
                    self.status = cyan("All sections collapsed");
                }
                KeyCode::Esc | KeyCode::Char('q') => {
                    return if self.changed {
                        Action::Prompt(Dialog::ConfirmQuit)
                    } else {
                        Action::Quit
                    };
                }
                _ => {}
            }
        }
        Action::Continue
    }

    /// The caller suspends alternate-screen mode before prompting.
    /// Only a confirmed quit can end the session. A failed save keeps it open.
    fn prompt(&mut self, action: Dialog) -> Result<bool> {
        match action {
            Dialog::AddItem => {
                let relay = self.fields[self.selected].pointer == "/relays";
                let label = if relay {
                    "Enter relay URL:"
                } else {
                    "Enter new value:"
                };
                loop {
                    let text = prompt::input(label, &[])?;
                    match self.add_item(&text) {
                        Ok(()) => break,
                        Err(error) => print!("{}\r\n", red(error.to_string())),
                    }
                }
            }
            Dialog::AddProperty => {
                let name = loop {
                    let name = prompt::input("Enter property name:", &[])?;
                    if !name.is_empty() && !name.contains(['.', '[', ']']) {
                        break name;
                    }
                    print!("{}\r\n", red("Invalid property name"));
                };
                let value = prompt::input(&format!("Enter value for {name}:"), &[])?;
                self.add_property(&name, value);
            }
            Dialog::Delete => {
                let value = render::safe(&as_text(self.current()));
                if prompt::confirm(&format!("Delete \"{value}\"?"), false)? {
                    self.delete();
                }
            }
            Dialog::ConfirmQuit => {
                print!("{}\r\n", yellow("You have unsaved changes."));
                print!("Save before exiting? (y/n)\r\n");
                return Ok(!prompt::confirm("Save before exiting?", true)? || self.save());
            }
        }
        Ok(false)
    }
}

fn as_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        _ => value.to_string(),
    }
}

fn number(text: &str) -> Result<Value> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(0.into());
    }
    if let Ok(n) = text.parse::<i64>() {
        return Ok(n.into());
    }
    let n: f64 = text
        .parse()
        .ok()
        .filter(|n: &f64| n.is_finite())
        .context("Invalid number")?;
    if n.fract() == 0.0 && n.abs() <= i64::MAX as f64 {
        Ok((n as i64).into())
    } else {
        Ok(n.into())
    }
}

fn edit_text(input: &mut String, key: KeyCode) {
    match key {
        KeyCode::Backspace => {
            input.pop();
        }
        KeyCode::Char(c) if !c.is_control() => input.push(c),
        _ => {}
    }
}

fn draw(frame: &str) -> Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(frame.as_bytes())?;
    out.flush()?;
    Ok(())
}

async fn open(path: &Path, display: &mut dyn FnMut(&str) -> Result<()>) -> Result<Editor> {
    let result = fs::read_to_string(path)
        .map_err(anyhow::Error::from)
        .and_then(|s| super::json::parse(&s).map_err(|e| anyhow::anyhow!("SyntaxError: {e}")));
    let config = match result {
        Ok(value) if value.is_object() => value,
        Ok(_) => json!({}),
        Err(error) => {
            display(&render::error(path, &error, !path.exists()))?;
            tokio::time::sleep(Duration::from_secs(3)).await;
            bail!(Exit(1));
        }
    };
    let issues = validate(&config);
    if !issues.is_empty() {
        display(&render::validation(&issues))?;
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    Ok(Editor::new(path, config, issues.is_empty()))
}

async fn session(path: &Path) -> Result<()> {
    ensure!(
        io::stdout().is_terminal() && io::stdin().is_terminal(),
        "Config editor requires an interactive terminal"
    );
    // Keep input raw even as dialogs switch between the main and alternate
    // screens. Otherwise a quick Enter can be translated to Ctrl-J in the
    // gap between dropping a screen guard and opening the next prompt.
    let _raw = RawMode::enter()?;
    let mut terminal_guard = TerminalGuard::enter()?;
    let mut editor = open(path, &mut draw).await?;
    let mut blink = true;
    loop {
        let (cols, rows) = terminal::size()?;
        draw(&editor.render(cols.into(), rows.into(), blink))?;
        if (editor.editing.is_some() || editor.picker.as_ref().is_some_and(|p| p.manual.is_some()))
            && !event::poll(Duration::from_millis(500))?
        {
            blink = !blink;
            continue;
        }
        blink = true;
        if let Some(key) = prompt::key_code(event::read()?)? {
            match editor.handle(key) {
                Action::Continue => {}
                Action::Quit => return Ok(()),
                Action::ChooseBunker => editor.start_picker(bunker::list().await),
                Action::Prompt(action) => {
                    drop(terminal_guard);
                    if editor.prompt(action)? {
                        if !editor.changed {
                            let _guard = TerminalGuard::enter()?;
                            draw(&editor.render(cols.into(), rows.into(), true))?;
                            tokio::time::sleep(Duration::from_secs(1)).await;
                        }
                        return Ok(());
                    }
                    terminal_guard = TerminalGuard::enter()?;
                }
            }
        }
    }
}

fn editor_error(error: anyhow::Error) -> anyhow::Error {
    if error.is::<Exit>() {
        return error;
    }
    let message = format!("Error in config editor: {error}");
    Logger::new("error-utils").error(&message);
    anyhow::anyhow!(message)
}

pub(super) async fn run(path: &Path) -> Result<()> {
    session(path).await.map_err(editor_error)
}
