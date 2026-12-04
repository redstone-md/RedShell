//! Writes settings changes into an existing `config.toml` in place.
//!
//! The old and new settings are both turned into TOML value trees and
//! compared key by key; only the keys whose values differ are edited in the
//! user's document. Comments, ordering, formatting and keys RedShell doesn't
//! know are left alone, the way VS Code, Zed and WezTerm treat user config.

use anyhow::Context as _;
use serde::Serialize;
use toml::{Table, Value};
use toml_edit::{ArrayOfTables, DocumentMut, Item, TableLike};

/// `text` edited so it holds every value that differs between `old` and
/// `new`, in the line endings `text` uses.
///
/// A key already in the file is updated even when it goes back to its
/// default; a key missing from the file is added only when its new value
/// differs from `defaults`, so the file never fills up with defaults. A value
/// that becomes unset (`None`) loses its key.
pub(crate) fn apply_changes<T: Serialize>(text: &str, old: &T, new: &T, defaults: &T) -> anyhow::Result<String> {
    let mut doc: DocumentMut = text.parse()?;
    patch_table(doc.as_table_mut(), &tree(old)?, &tree(new)?, Some(&tree(defaults)?))?;
    // `toml_edit` writes `\n`; a file saved on Windows keeps its `\r\n`.
    let edited = doc.to_string();
    Ok(if text.contains("\r\n") { edited.replace("\r\n", "\n").replace('\n', "\r\n") } else { edited })
}

/// The value tree of `value` as written to a file. Going through the text
/// keeps `f32` values short (`1.35`, not `1.350000023841858`).
fn tree<T: Serialize>(value: &T) -> anyhow::Result<Table> {
    Ok(toml::from_str(&toml::to_string(value)?)?)
}

fn patch_table(doc: &mut dyn TableLike, old: &Table, new: &Table, defaults: Option<&Table>) -> anyhow::Result<()> {
    for key in old.keys().filter(|key| !new.contains_key(*key)) {
        remove_key(doc, key);
    }
    for (key, value) in new {
        let old_value = old.get(key);
        if old_value != Some(value) {
            patch_value(doc, key, old_value, value, defaults.and_then(|d| d.get(key)))?;
        }
    }
    Ok(())
}

/// Brings `doc[key]` from `old` to `new`, descending into tables and arrays
/// of tables so that untouched parts keep their formatting.
fn patch_value(
    doc: &mut dyn TableLike,
    key: &str,
    old: Option<&Value>,
    new: &Value,
    default: Option<&Value>,
) -> anyhow::Result<()> {
    let empty = Table::new();
    let old_table = old.and_then(Value::as_table).unwrap_or(&empty);
    let Some(item) = doc.get_mut(key) else {
        if let Value::Table(new) = new {
            let mut table = toml_edit::Table::new();
            table.set_implicit(true);
            patch_table(&mut table, old_table, new, default.and_then(Value::as_table))?;
            if !table.is_empty() {
                doc.insert(key, Item::Table(table));
            }
        } else if default != Some(new) {
            doc.insert(key, to_item(new)?);
        }
        return Ok(());
    };
    if let (Some(table), Value::Table(new)) = (item.as_table_like_mut(), new) {
        return patch_table(table, old_table, new, default.and_then(Value::as_table));
    }
    if let (Some(tables), Some(Value::Array(old)), Value::Array(new)) = (item.as_array_of_tables_mut(), old, new)
        && tables.len() == old.len()
    {
        return patch_array_of_tables(tables, old, new);
    }
    if let (Some(array), Some(Value::Array(old)), Value::Array(new)) = (item.as_array(), old, new) {
        let kept = with_unknown_names(array, old, new);
        return replace(item, &Value::Array(kept));
    }
    replace(item, new)
}

/// Edits `[[...]]` entries in place, so each keeps its comments and the keys
/// RedShell doesn't know. Entries are matched by `name` when every entry has
/// a distinct one (SSH hosts), so removing or reordering entries moves
/// nothing onto a neighbour; otherwise they are matched by position.
fn patch_array_of_tables(tables: &mut ArrayOfTables, old: &[Value], new: &[Value]) -> anyhow::Result<()> {
    let sources = match (distinct_names(old), distinct_names(new)) {
        (Some(old_names), Some(new_names)) => sources_by_name(&old_names, &new_names),
        _ => (0..new.len()).map(|i| (i < old.len()).then_some(i)).collect(),
    };
    let mut existing: Vec<Option<toml_edit::Table>> = std::mem::take(tables).into_iter().map(Some).collect();
    // Entries print in the order of their positions in the document, so the
    // kept ones get their positions handed out again in their new order.
    let mut positions: Vec<isize> =
        sources.iter().flatten().filter_map(|&i| existing[i].as_ref()?.position()).collect();
    positions.sort_unstable();
    let mut positions = positions.into_iter();
    for (value, source) in new.iter().zip(sources) {
        let kept = source.and_then(|i| Some((existing[i].take()?, old[i].as_table()?)));
        let table = match (kept, value.as_table()) {
            (Some((mut table, old)), Some(new)) => {
                patch_table(&mut table, old, new, None)?;
                let position = positions.next();
                if position != table.position() {
                    table.set_position(position);
                    unpin_nested(&mut table);
                }
                table
            }
            _ => to_table(value)?,
        };
        tables.push(table);
    }
    Ok(())
}

/// Lets the tables inside `table` (`[[ssh.hosts.forwards]]`) print right
/// after it: it moved, and their own positions would leave them under the
/// entry that took its place.
fn unpin_nested(table: &mut toml_edit::Table) {
    for (_, item) in table.iter_mut() {
        let nested: Vec<&mut toml_edit::Table> = match item {
            Item::Table(t) => vec![t],
            Item::ArrayOfTables(tables) => tables.iter_mut().collect(),
            _ => continue,
        };
        for t in nested {
            t.set_position(None);
            unpin_nested(t);
        }
    }
}

/// For each new entry, the old entry it continues: the one with its name,
/// else (a rename) the old entry at its position that no name claimed.
fn sources_by_name(old: &[&str], new: &[&str]) -> Vec<Option<usize>> {
    let mut sources: Vec<_> = new.iter().map(|name| old.iter().position(|o| o == name)).collect();
    for i in 0..sources.len().min(old.len()) {
        if sources[i].is_none() && !sources.contains(&Some(i)) {
            sources[i] = Some(i);
        }
    }
    sources
}

/// The `name` of every entry, or `None` unless all have a distinct one.
fn distinct_names(entries: &[Value]) -> Option<Vec<&str>> {
    let names: Vec<&str> = entries.iter().map(|e| e.get("name")?.as_str()).collect::<Option<_>>()?;
    let distinct = names.iter().enumerate().all(|(i, name)| !names[..i].contains(name));
    distinct.then_some(names)
}

/// `new` plus the strings of the file's list that the loaded settings lack:
/// names only a newer version knows, dropped on load (an unknown sidebar
/// section). Each stays after the element it followed in the file.
fn with_unknown_names(file: &toml_edit::Array, old: &[Value], new: &[Value]) -> Vec<Value> {
    let mut out = new.to_vec();
    let mut insert_at = 0;
    for name in file.iter().filter_map(|v| v.as_str()).map(|s| Value::String(s.to_owned())) {
        if let Some(i) = out.iter().position(|v| *v == name) {
            insert_at = i + 1;
        } else if !old.contains(&name) {
            out.insert(insert_at, name);
            insert_at += 1;
        }
    }
    out
}

/// Replaces a value, keeping the spacing and end-of-line comment around it.
fn replace(item: &mut Item, new: &Value) -> anyhow::Result<()> {
    let mut replacement = to_item(new)?;
    if let (Some(old), Item::Value(value)) = (item.as_value(), &mut replacement) {
        *value.decor_mut() = old.decor().clone();
    }
    *item = replacement;
    Ok(())
}

/// Removes `key`; the comment lines above it stay, above the next key.
fn remove_key(doc: &mut dyn TableLike, key: &str) {
    let Some(at) = doc.iter().position(|(k, _)| k == key) else { return };
    let prefix = doc.key(key).and_then(|k| k.leaf_decor().prefix()).and_then(|p| p.as_str()).map(str::to_owned);
    doc.remove(key);
    let Some(prefix) = prefix.filter(|p| p.contains('#')) else { return };
    if let Some((mut next, _)) = doc.iter_mut().skip(at).find(|(_, item)| item.is_value()) {
        let decor = next.leaf_decor_mut();
        let rest = decor.prefix().and_then(|p| p.as_str()).unwrap_or_default();
        let merged = format!("{prefix}{rest}");
        decor.set_prefix(merged);
    }
}

/// A new item for `value`: `[[...]]` entries for a list of tables, otherwise
/// a plain value.
fn to_item(value: &Value) -> anyhow::Result<Item> {
    if let Value::Array(values) = value
        && !values.is_empty()
        && values.iter().all(Value::is_table)
    {
        let mut tables = ArrayOfTables::new();
        for value in values {
            tables.push(to_table(value)?);
        }
        return Ok(Item::ArrayOfTables(tables));
    }
    Ok(Item::Value(to_value(value)?))
}

fn to_table(value: &Value) -> anyhow::Result<toml_edit::Table> {
    match to_value(value)? {
        toml_edit::Value::InlineTable(table) => Ok(table.into_table()),
        other => anyhow::bail!("expected a table, got {other}"),
    }
}

/// Converts between the two crates' value types through TOML text, which
/// `toml` writes and `toml_edit` reads.
fn to_value(value: &Value) -> anyhow::Result<toml_edit::Value> {
    let text = value.to_string();
    text.parse().with_context(|| format!("cannot re-read the value {text}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{
        ConfirmPolicy, CursorStyle, DEFAULT_CONFIG_TEMPLATE, PortForward, Settings, SidebarSection, SshHost,
    };

    /// `text` after `change` was saved into it. Also checks that the result
    /// loads as exactly the changed settings.
    fn edited(text: &str, change: impl FnOnce(&mut Settings)) -> String {
        let old = Settings::from_toml(text).unwrap();
        let mut new = old.clone();
        change(&mut new);
        let out = apply_changes(text, &old, &new, &Settings::default()).unwrap();
        assert_eq!(Settings::from_toml(&out).unwrap(), new, "the file loads as the new settings:\n{out}");
        out
    }

    /// The lines of `after` that are not in `before`, and the other way round.
    fn line_diff<'a>(before: &'a str, after: &'a str) -> (Vec<&'a str>, Vec<&'a str>) {
        let added = after.lines().filter(|l| !before.lines().any(|b| b == *l)).collect();
        let removed = before.lines().filter(|l| !after.lines().any(|a| a == *l)).collect();
        (added, removed)
    }

    #[test]
    fn a_change_touches_only_its_line_and_keeps_comments() {
        let out = edited(DEFAULT_CONFIG_TEMPLATE, |s| s.appearance.theme = "nord".into());
        let (added, removed) = line_diff(DEFAULT_CONFIG_TEMPLATE, &out);
        assert_eq!(
            added,
            ["theme = \"nord\"          # any built-in, file in themes/ (tweakcn CSS or TOML), or plugin theme"]
        );
        assert_eq!(removed.len(), 1);
        assert_eq!(out.lines().count(), DEFAULT_CONFIG_TEMPLATE.lines().count());
    }

    #[test]
    fn unchanged_values_keep_their_spelling() {
        let text =
            "# mine\n[appearance]\nfont_size = 18 # big\nline_height = 1.35\nfuture_key = \"x\"\n\n[later]\na = 1\n";
        let out = edited(text, |s| s.appearance.cursor_style = CursorStyle::Bar);
        assert_eq!(
            out,
            "# mine\n[appearance]\nfont_size = 18 # big\nline_height = 1.35\nfuture_key = \"x\"\ncursor_style = \"bar\"\n\n[later]\na = 1\n"
        );
    }

    #[test]
    fn floats_are_written_short() {
        let out = edited("[appearance]\nline_height = 1.35\n", |s| s.appearance.line_height = 1.4);
        assert_eq!(out, "[appearance]\nline_height = 1.4\n");
    }

    #[test]
    fn missing_keys_are_added_only_when_not_default() {
        let text = "[appearance]\ntheme = \"nord\"\n";
        let out = edited(text, |s| s.appearance.show_sidebar = false);
        assert_eq!(out, "[appearance]\ntheme = \"nord\"\nshow_sidebar = false\n");
        // Back to the default: the key stays, with the default value.
        let out = edited(&out, |s| s.appearance.show_sidebar = true);
        assert_eq!(out, "[appearance]\ntheme = \"nord\"\nshow_sidebar = true\n");

        // A change to the default value of a key the file lacks adds nothing.
        let mut old = Settings::default();
        old.appearance.sidebar_width = 300.0;
        assert_eq!(apply_changes(text, &old, &Settings::default(), &Settings::default()).unwrap(), text);
    }

    #[test]
    fn new_tables_are_created_only_when_needed() {
        let out = edited("[appearance]\ntheme = \"nord\"\n", |s| {
            s.safety.confirm_quit = ConfirmPolicy::Never;
            s.terminal.env.insert("EDITOR".into(), "vim".into());
        });
        assert_eq!(
            out,
            "[appearance]\ntheme = \"nord\"\n\n[terminal.env]\nEDITOR = \"vim\"\n\n[safety]\nconfirm_quit = \"never\"\n"
        );
    }

    #[test]
    fn lists_are_replaced_with_their_comment_kept() {
        let out = edited(DEFAULT_CONFIG_TEMPLATE, |s| s.appearance.set_sidebar_section(SidebarSection::Recent, true));
        let (added, _) = line_diff(DEFAULT_CONFIG_TEMPLATE, &out);
        assert_eq!(
            added,
            [
                "sidebar_sections = [\"sessions\", \"hosts\", \"recent\"]  # sessions | shells | agents | hosts | servers | multiplexer | recent"
            ]
        );
    }

    #[test]
    fn keybindings_are_edited_one_key_at_a_time() {
        let text = "[keybindings]\n# mine\n\"ctrl-k\" = \"tab.new\" # new tab\n\"ctrl-j\" = \"tab.close\"\n";
        let out = edited(text, |s| {
            s.keybindings.insert("ctrl-l".into(), "pane.split_right".into());
            s.keybindings.insert("ctrl-j".into(), String::new());
        });
        assert_eq!(
            out,
            "[keybindings]\n# mine\n\"ctrl-k\" = \"tab.new\" # new tab\n\"ctrl-j\" = \"\"\nctrl-l = \"pane.split_right\"\n"
        );
        let out = edited(&out, |s| {
            s.keybindings.remove("ctrl-j");
        });
        assert_eq!(out, "[keybindings]\n# mine\n\"ctrl-k\" = \"tab.new\" # new tab\nctrl-l = \"pane.split_right\"\n");
    }

    #[test]
    fn ssh_hosts_are_edited_in_place() {
        let text = "[[ssh.hosts]]\n# the box\nname = \"a\"\nhost = \"a.example\" # lan\n\n[[ssh.hosts]]\nname = \"b\"\nhost = \"b.example\"\n";
        let out = edited(text, |s| s.ssh.hosts[0].user = Some("me".into()));
        let first = "[[ssh.hosts]]\n# the box\nname = \"a\"\nhost = \"a.example\" # lan\nuser = \"me\"\n";
        assert_eq!(out, format!("{first}\n[[ssh.hosts]]\nname = \"b\"\nhost = \"b.example\"\n"));
        let out = edited(&out, |s| {
            s.ssh.hosts.pop();
            s.ssh.hosts.push(SshHost { name: "c".into(), host: "c.example".into(), ..Default::default() });
            s.ssh.hosts.push(SshHost {
                name: "d".into(),
                host: "d.example".into(),
                group: Some("work".into()),
                ..Default::default()
            });
        });
        assert!(out.starts_with(first), "{out}");
        // New entries keep the field order of `SshHost`: the name first.
        assert!(out.ends_with("[[ssh.hosts]]\nname = \"d\"\nhost = \"d.example\"\ngroup = \"work\"\n"), "{out}");
        assert!(!out.contains("b.example"));
        let out = edited(&out, |s| s.ssh.hosts.truncate(1));
        assert_eq!(out.matches("[[ssh.hosts]]").count(), 1);
        assert!(!out.contains("c.example"));
    }

    #[test]
    fn ssh_hosts_keep_their_comments_by_name() {
        let host =
            |name: &str| format!("[[ssh.hosts]]\n# {name} notes\nname = \"{name}\"\nhost = \"{name}.example\"\n");
        let text = [host("a"), host("b"), host("c")].join("\n");
        let out = edited(&text, |s| {
            s.ssh.hosts.remove(1);
        });
        assert_eq!(out, [host("a"), host("c")].join("\n"));
        let out = edited(&text, |s| s.ssh.hosts.swap(0, 2));
        let at = |name: &str| out.find(&host(name)).unwrap_or_else(|| panic!("{name} kept whole in {out}"));
        assert!(at("c") < at("b") && at("b") < at("a"), "{out}");
        let out = edited(&text, |s| {
            s.ssh.hosts.insert(0, SshHost { name: "z".into(), host: "z.example".into(), ..Default::default() });
        });
        assert!(out.ends_with(&[host("a"), host("b"), host("c")].join("\n")), "{out}");
    }

    #[test]
    fn ssh_hosts_without_distinct_names_are_matched_by_position() {
        let text =
            "[[ssh.hosts]]\n# one\nname = \"x\"\nhost = \"1\"\n\n[[ssh.hosts]]\n# two\nname = \"x\"\nhost = \"2\"\n";
        let out = edited(text, |s| s.ssh.hosts[1].host = "3".into());
        assert_eq!(out, text.replace("\"2\"", "\"3\""));
    }

    #[test]
    fn a_renamed_ssh_host_keeps_its_comments() {
        let text =
            "[[ssh.hosts]]\n# one\nname = \"a\"\nhost = \"1\"\n\n[[ssh.hosts]]\n# two\nname = \"b\"\nhost = \"2\"\n";
        let out = edited(text, |s| s.ssh.hosts[1].name = "c".into());
        assert_eq!(out, text.replace("\"b\"", "\"c\""));
    }

    #[test]
    fn a_new_ssh_host_is_written_without_empty_fields() {
        let out =
            edited("", |s| s.ssh.hosts.push(SshHost { name: "box".into(), port: Some(2200), ..Default::default() }));
        assert_eq!(out, "[[ssh.hosts]]\nname = \"box\"\nport = 2200\n");
        let out = edited(&out.replace("port", "host = \"10.0.0.5\"\nport"), |s| s.ssh.hosts[0].host.clear());
        assert_eq!(out, "[[ssh.hosts]]\nname = \"box\"\nport = 2200\n");
    }

    fn forward(port: u16) -> PortForward {
        PortForward { bind_port: port, target_host: Some("db".into()), target_port: Some(5432), ..Default::default() }
    }

    #[test]
    fn a_hosts_forwards_are_added_changed_and_removed() {
        let text = "[[ssh.hosts]]\n# the box\nname = \"a\"\nhost = \"a.example\"\n\n[[ssh.hosts]]\nname = \"b\"\n";
        let out = edited(text, |s| s.ssh.hosts[0].forwards.push(forward(8080)));
        assert!(out.starts_with("[[ssh.hosts]]\n# the box\nname = \"a\"\n"), "{out}");
        let out = edited(&out, |s| {
            s.ssh.hosts[0].forwards[0].auto_start = true;
            s.ssh.hosts[0].forwards.push(forward(8081));
        });
        let out = edited(&out, |s| {
            s.ssh.hosts[0].forwards.remove(0);
        });
        assert!(!out.contains("8080"), "{out}");
        let out = edited(&out, |s| s.ssh.hosts[0].forwards.clear());
        assert!(!out.contains("forwards"), "{out}");
    }

    #[test]
    fn hand_written_forwards_stay_with_their_host() {
        let text = "[[ssh.hosts]]\nname = \"a\"\n\n[[ssh.hosts.forwards]]\nbind_port = 1\n\n\
                    [[ssh.hosts]]\nname = \"b\"\n\n[[ssh.hosts.forwards]]\nbind_port = 2\n\n\
                    [[ssh.hosts]]\nname = \"c\"\n";
        let out = edited(text, |s| {
            s.ssh.hosts.remove(0);
        });
        assert!(out.contains("bind_port = 2") && !out.contains("bind_port = 1"), "{out}");
        edited(text, |s| s.ssh.hosts.swap(0, 2));
        edited(text, |s| s.ssh.hosts[1].forwards.push(forward(3)));
        edited(text, |s| {
            s.ssh.hosts.push(SshHost { name: "d".into(), forwards: vec![forward(4)], ..Default::default() })
        });
    }

    #[test]
    fn list_names_unknown_to_this_version_survive_a_change() {
        let text = "[appearance]\nsidebar_sections = [\"sessions\", \"widgets\", \"hosts\"]\n";
        let out = edited(text, |s| s.appearance.set_sidebar_section(SidebarSection::Recent, true));
        assert_eq!(out, "[appearance]\nsidebar_sections = [\"sessions\", \"widgets\", \"hosts\", \"recent\"]\n");
        let out = edited(&out, |s| s.appearance.set_sidebar_section(SidebarSection::Sessions, false));
        assert_eq!(out, "[appearance]\nsidebar_sections = [\"widgets\", \"hosts\", \"recent\"]\n");
        // Names this version knows still go when removed.
        let out = edited("[appearance]\nfont_fallbacks = [\"A\", \"B\"]\n", |s| {
            s.appearance.font_fallbacks.retain(|f| f != "A")
        });
        assert_eq!(out, "[appearance]\nfont_fallbacks = [\"B\"]\n");
    }

    #[test]
    fn first_ssh_host_becomes_an_array_of_tables() {
        let out = edited("[ssh]\nimport_ssh_config = true\n", |s| {
            s.ssh.hosts.push(SshHost { name: "a".into(), host: "a.example".into(), ..Default::default() });
        });
        assert!(out.starts_with("[ssh]\nimport_ssh_config = true\n\n[[ssh.hosts]]\n"), "{out}");
    }

    #[test]
    fn unsetting_a_value_removes_its_key_but_not_the_comments_above() {
        let text = "[terminal]\n# the shell\nshell = \"/bin/fish\" # fish!\ncopy_on_select = true\n";
        let out = edited(text, |s| s.terminal.shell = None);
        assert_eq!(out, "[terminal]\n# the shell\ncopy_on_select = true\n");
    }

    #[test]
    fn inline_and_dotted_tables_are_edited_in_place() {
        let text = "terminal.copy_on_select = true\n\n[agents]\nargs = { aider = [\"--x\"] }\n";
        let out = edited(text, |s| {
            s.terminal.copy_on_select = false;
            s.agents.args.insert("codex".into(), vec!["-y".into()]);
        });
        assert!(out.starts_with("terminal.copy_on_select = false\n\n[agents]\nargs = { aider = [\"--x\"]"), "{out}");
    }

    #[test]
    fn windows_line_endings_survive() {
        let text = "# mine\r\n[appearance]\r\ntheme = \"nord\" # x\r\nfont_size = 18\r\n\r\n[terminal]\r\ncopy_on_select = true\r\n";
        let out = edited(text, |s| s.appearance.theme = "dracula".into());
        assert_eq!(out, text.replace("nord", "dracula"));
    }
}
