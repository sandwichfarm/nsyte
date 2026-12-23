use super::*;
use crate::{config::read, ui::strip_ansi};
use crossterm::event::KeyCode::*;
use tempfile::tempdir;

impl Editor {
    fn select_field(&mut self, key: &str) {
        self.selected = self
            .fields
            .iter()
            .position(|f| f.key == key)
            .unwrap_or_else(|| panic!("no field {key}"));
    }

    fn select_and_enter(&mut self, key: &str) -> Action {
        self.select_field(key);
        self.handle(Enter)
    }

    fn type_in(&mut self, text: &str) {
        for c in text.chars() {
            assert_eq!(self.handle(Char(c)), Action::Continue);
        }
    }

    fn replace_text(&mut self, text: &str) {
        for _ in 0..self.editing.as_ref().unwrap().chars().count() {
            self.handle(Backspace);
        }
        self.type_in(text);
        self.handle(Enter);
    }

    fn frame(&self) -> String {
        strip_ansi(&self.render(140, 44, true))
    }
}

#[tokio::test(start_paused = true)]
async fn open_reports_errors_and_allows_repair() -> Result<()> {
    let dir = tempdir()?;
    let file = dir.path().join("config.json");
    for (input, message) in [
        (None, "Config file not found:"),
        (Some("{"), "Failed to read config file: SyntaxError:"),
    ] {
        if let Some(text) = input {
            fs::write(&file, text)?;
        }
        let result = open(&file, &mut |screen| {
            assert!(screen.contains(message));
            assert!(screen.contains("Exiting in 3 seconds"));
            Ok(())
        })
        .await;
        assert!(result.is_err());
    }
    fs::write(&file, "null")?;
    let mut empty = open(&file, &mut |screen| {
        assert!(screen.contains("Configuration Validation Issues"));
        assert!(screen.contains("required property 'servers'"));
        Ok(())
    })
    .await?;
    assert!(
        empty
            .frame()
            .contains("Configuration has validation errors")
    );
    for key in [Enter, Delete, Down, Up, Char('?')] {
        assert_eq!(empty.handle(key), Action::Continue);
    }
    assert_eq!(empty.handle(Esc), Action::Quit);
    let source = json!({"relays":[],"servers":[],"title":"okay"});
    fs::write(&file, source.to_string())?;
    let editor = open(&file, &mut |_| panic!("unexpected warning")).await?;
    assert_eq!(editor.config, source);
    assert!(editor.frame().contains("Configuration loaded"));
    Ok(())
}

#[test]
fn edit_scalar_values_reset_then_save_and_preserve_field_order() -> Result<()> {
    let dir = tempdir()?;
    let file = dir.path().join("config.json");
    let original = json!({"title":"Trail","id":null,"description":"", "publishServerList":false,
        "fallback":"index.html","relays":[],"servers":[]});
    let mut e = Editor::new(&file, original.clone(), true);
    let frame = e.frame();
    assert!(frame.contains("nsyte config"));
    assert!(frame.contains("Site title"));
    assert!(frame.contains("<empty>"));
    e.handle(Char('h'));
    assert!(e.frame().contains("Hide help"));
    e.handle(Char('s'));
    assert!(e.status.contains("No changes to save"));
    assert_eq!(e.handle(Delete), Action::Continue);
    assert_eq!(e.handle(Char('r')), Action::Continue);
    assert!(e.status.contains("No changes to save"));
    e.handle(Enter);
    e.handle(Char('\u{1b}'));
    assert_eq!(e.editing.as_deref(), Some("Trail"));
    assert!(e.frame().contains("Trail_"));
    assert!(e.frame().contains("BACKSPACE Delete"));
    assert!(!e.render(120, 40, false).contains("Trail_"));
    e.type_in(" 😅");
    e.handle(Left);
    e.handle(Backspace);
    e.handle(Esc);
    assert_eq!(e.config, original);
    e.handle(Enter);
    e.type_in(" Notes");
    e.handle(Enter);
    assert!(e.frame().contains("Unsaved changes"));
    assert_eq!(e.handle(Char('q')), Action::Prompt(Dialog::ConfirmQuit));
    e.handle(Char('r'));
    assert_eq!(e.config, original);
    e.select_and_enter("publishServerList");
    assert_eq!(e.editing.as_deref(), Some(""));
    e.type_in("true");
    e.handle(Enter);
    assert_eq!(e.config["publishServerList"], true);
    e.select_and_enter("id");
    e.replace_text("site");
    assert!(!e.save());
    assert!(e.status.contains("Validation failed:"));
    assert!(e.changed);
    assert!(!file.exists());
    e.select_and_enter("id");
    e.replace_text("");
    assert!(e.save());
    assert!(read(&file)?.unwrap().publish_server_list);
    assert_eq!(
        fs::read_to_string(&file)?,
        serde_json::to_string_pretty(&e.config)?
    );
    e.select_and_enter("description");
    e.replace_text("Text");
    e.path = dir.path().to_owned();
    assert!(!e.save());
    assert!(e.status.contains("Save failed:"));
    assert!(e.changed);
    e.handle(Char('r'));
    assert_eq!(e.config["description"], "");
    assert_eq!(e.handle(Char('q')), Action::Quit);
    Ok(())
}

#[test]
fn relay_add_edit_collapse_and_delete() -> Result<()> {
    let dir = tempdir()?;
    let mut e = Editor::new(
        &dir.path().join("site.json"),
        json!({"relays":[],"servers":[]}),
        true,
    );
    assert!(e.frame().contains("press ENTER to expand"));
    e.handle(Enter);
    assert!(e.frame().contains("<Add new item>"));
    assert!(e.frame().contains("ESC Collapse all"));
    e.handle(Enter);
    assert!(e.status.contains("Array collapsed"));
    e.handle(Enter);
    e.handle(Down);
    assert_eq!(e.handle(Delete), Action::Continue);
    assert_eq!(e.current(), &json!([]));
    assert!(!e.changed);
    assert_eq!(e.handle(Enter), Action::Prompt(Dialog::AddItem));
    assert!(e.frame().contains("Add a new item"));
    e.add_item("")?;
    assert!(!e.changed);
    assert!(e.add_item("not a url").is_err());
    e.add_item("relay.example.org")?;
    assert_eq!(e.config["relays"][0], "wss://relay.example.org/");
    e.handle(Enter);
    e.replace_text("bad url");
    assert!(e.status.contains("Invalid relay URL"));
    e.replace_text("ws://localhost:9000");
    assert_eq!(e.config["relays"][0], "ws://localhost:9000/");
    assert!(e.frame().contains("Item 1"));
    assert_eq!(e.handle(Backspace), Action::Prompt(Dialog::Delete));
    e.delete();
    assert!(e.status.contains("Item deleted"));
    assert_eq!(e.config["relays"], json!([]));
    e.select_and_enter("servers");
    e.handle(Down);
    e.add_item("https://server.example")?;
    e.handle(Esc);
    assert!(e.status.contains("All sections collapsed"));
    assert!(e.expanded.is_empty());
    assert!(e.selected < e.fields.len());
    assert!(e.save());
    Ok(())
}

#[test]
fn profiles_and_nested_objects_preserve_json_pointer_boundaries() -> Result<()> {
    let dir = tempdir()?;
    let mut e = Editor::new(
        &dir.path().join("site.json"),
        json!({
            "relays":[],"servers":[],"profile":{"name":"Alice", "a/b~c":"old"}
        }),
        false,
    );
    e.select_and_enter("profile");
    assert!(e.frame().contains("{2 fields}"));
    assert!(e.frame().contains("<Add new property>"));
    e.select_and_enter("profile.a/b~c");
    e.replace_text("updated");
    assert_eq!(e.config["profile"]["a/b~c"], "updated");
    assert_eq!(e.handle(Delete), Action::Prompt(Dialog::Delete));
    e.delete();
    assert!(e.status.contains("Property deleted"));
    assert_eq!(
        e.select_and_enter("profile.+"),
        Action::Prompt(Dialog::AddProperty)
    );
    assert!(e.frame().contains("Add a new property to this object"));
    e.add_property("about", "A short bio".into());
    assert_eq!(
        e.config["profile"],
        json!({"name":"Alice","about":"A short bio"})
    );
    assert!(e.save());
    assert_eq!(e.handle(Esc), Action::Continue);
    assert_eq!(e.handle(Esc), Action::Quit);
    Ok(())
}

#[test]
fn editing_kinds_and_web_patterns_keeps_native_types() -> Result<()> {
    let dir = tempdir()?;
    let mut e = Editor::new(
        &dir.path().join("site.json"),
        json!({
            "relays":[],"servers":[],"appHandler":{"kinds":[0],"platforms":{"web":{"patterns":[]}}}
        }),
        true,
    );
    e.select_and_enter("appHandler");
    assert!(e.frame().contains("{...}"));
    e.select_and_enter("appHandler.kinds");
    assert!(e.frame().contains("<empty>"));
    e.select_and_enter("appHandler.kinds[0]");
    assert_eq!(e.editing.as_deref(), Some(""));
    e.type_in("12");
    e.handle(Enter);
    assert_eq!(e.config["appHandler"]["kinds"][0], 12);
    assert!(e.frame().contains("12 (editable)"));
    e.select_and_enter("appHandler.kinds[0]");
    e.replace_text("abc");
    assert!(e.status.contains("Invalid number"));
    e.replace_text("1");
    assert_eq!(
        e.select_and_enter("appHandler.kinds[+]"),
        Action::Prompt(Dialog::AddItem)
    );
    e.add_item("30023")?;
    assert_eq!(e.config["appHandler"]["kinds"], json!([1, 30023]));
    for key in [
        "appHandler.platforms",
        "appHandler.platforms.web",
        "appHandler.platforms.web.patterns",
    ] {
        e.select_and_enter(key);
    }
    assert_eq!(
        e.select_and_enter("appHandler.platforms.web.patterns[+]"),
        Action::Prompt(Dialog::AddItem)
    );
    e.add_item("https://hello.org/<bech32>")?;
    e.handle(Enter);
    e.select_and_enter("appHandler.platforms.web.patterns[0].url");
    e.replace_text("https://hello.org/p/<bech32>");
    assert_eq!(
        e.config["appHandler"]["platforms"]["web"]["patterns"][0]["url"],
        "https://hello.org/p/<bech32>"
    );
    assert!(e.save());
    assert_eq!(number("")?, json!(0));
    assert_eq!(number("1e2")?, json!(100));
    assert_eq!(number("2.5")?, json!(2.5));
    assert_eq!(number("1e20")?, json!(1e20));
    assert!(number("inf").is_err());
    Ok(())
}

#[test]
fn bunker_overlay_handles_account_and_manual_npub_selection() -> Result<()> {
    let dir = tempdir()?;
    let a = "11".repeat(32);
    let b = "22".repeat(32);
    let mut e = Editor::new(
        &dir.path().join("site.json"),
        json!({"bunkerPubkey":b,"relays":[],"servers":[]}),
        true,
    );
    assert!(e.frame().contains("[bunker]"));
    assert_eq!(e.handle(Enter), Action::ChooseBunker);
    e.start_picker(Err(anyhow::anyhow!("offline")));
    assert!(e.status.contains("Failed to load bunkers"));
    e.start_picker(Ok(vec![a.clone(), b.clone()]));
    assert_eq!(e.picker.as_ref().unwrap().selected, 1);
    assert!(e.frame().contains("Select Bunker"));
    assert!(e.frame().contains("Enter npub manually"));
    e.handle(Up);
    e.handle(Char('x'));
    e.handle(Enter);
    assert_eq!(e.config["bunkerPubkey"], a);
    e.start_picker(Ok(vec![a.clone()]));
    e.handle(Down);
    e.handle(Enter);
    e.type_in("not-an-npub");
    assert!(e.frame().contains("not-an-npub_"));
    let hidden = strip_ansi(&e.render(140, 44, false));
    assert!(hidden.contains("not-an-npub"));
    assert!(!hidden.contains("not-an-npub_"));
    e.handle(Enter);
    assert!(e.status.contains("Invalid npub format"));
    e.handle(Esc);
    e.handle(Esc);
    assert!(e.status.contains("Bunker selection cancelled"));
    e.start_picker(Ok(vec![]));
    e.handle(Enter);
    let npub = resolve::npub(&b)?;
    e.type_in(&npub);
    e.handle(Enter);
    assert_eq!(e.config["bunkerPubkey"], b);
    assert!(e.picker.is_none());
    assert!(e.save());
    Ok(())
}

#[test]
fn render_sanitizes_control_characters_and_handles_small_screens() {
    let mut e = Editor::new(
        Path::new("x\u{1b}[3J"),
        json!({"id":"","title":"mal\u{1b}[3J","bunkerPubkey":null}),
        true,
    );
    for f in &e.fields {
        assert!(f.description().is_some());
    }
    assert!(!e.render(80, 24, true).contains("\x1b[3J"));
    assert!(e.frame().contains("<empty>"));
    e.select_field("bunkerPubkey");
    e.start_picker(Ok(vec![]));
    for size in 0..15 {
        assert!(e.render(size, size, true).contains("nsyte config"));
    }
}

#[test]
fn replacing_an_expanded_container_with_a_scalar_removes_its_children() {
    let mut e = Editor::new(
        Path::new("config.json"),
        json!({"profile":{"name":"Me"}}),
        true,
    );
    e.select_and_enter("profile");
    assert!(e.fields.iter().any(|f| f.key == "profile.name"));
    e.config["profile"] = json!("invalid");
    e.refresh();
    assert_eq!(e.fields.len(), 1);
    assert_eq!(e.fields[0].key, "profile");
}

#[test]
fn editor_forwards_interrupts_without_turning_them_into_errors() {
    let error = editor_error(Exit(130).into());
    assert_eq!(error.downcast_ref::<Exit>().unwrap().0, 130);
}

#[test]
fn selected_field_help_tracks_navigation_and_pending_fallback_edits() {
    let mut e = Editor::new(
        Path::new("config.json"),
        json!({"relays":[],"servers":[],"description":"Journal","fallback":"index.html"}),
        true,
    );
    for help in [
        "List of Blossom servers for file storage",
        "Site description",
        "Fallback path for 404 errors",
    ] {
        assert_eq!(e.handle(Down), Action::Continue);
        assert!(e.frame().contains(help));
    }
    e.handle(Enter);
    e.type_in(".tmp");
    assert!(e.frame().contains("index.html.tmp_"));
    e.handle(Esc);
    assert_eq!(e.config["fallback"], "index.html");
    assert!(!e.changed);
    assert!(e.frame().contains("Fallback path for 404 errors"));
}
