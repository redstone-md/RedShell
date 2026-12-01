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
    replace(item, new)
}

/// Edits `[[...]]` entries one by one, adding or dropping entries at the end.
fn patch_array_of_tables(tables: &mut ArrayOfTables, old: &[Value], new: &[Value]) -> anyhow::Result<()> {
    for (i, value) in new.iter().enumerate() {
        match (tables.get_mut(i), old.get(i).and_then(Value::as_table), value.as_table()) {
            (Some(table), Some(old), Some(new)) => patch_table(table, old, new, None)?,
            (Some(table), _, _) => *table = to_table(value)?,
            (None, _, _) => tables.push(to_table(value)?),
        }
    }
    while tables.len() > new.len() {
        tables.remove(tables.len() - 1);
    }
    Ok(())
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
    use crate::settings::{ConfirmPolicy, CursorStyle, DEFAULT_CONFIG_TEMPLATE, Settings, SidebarSection, SshHost};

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
            "[appearance]\ntheme = \"nord\"\n\n[safety]\nconfirm_quit = \"never\"\n\n[terminal.env]\nEDITOR = \"vim\"\n"
        );
    }

    #[test]
    fn lists_are_replaced_with_their_comment_kept() {
        let out = edited(DEFAULT_CONFIG_TEMPLATE, |s| s.appearance.set_sidebar_section(SidebarSection::Recent, true));
        let (added, _) = line_diff(DEFAULT_CONFIG_TEMPLATE, &out);
        assert_eq!(
            added,
            [
                "sidebar_sections = [\"sessions\", \"hosts\", \"recent\"]  # sessions | shells | agents | hosts | multiplexer | recent"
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
            s.ssh.hosts.push(SshHost { name: "d".into(), host: "d.example".into(), ..Default::default() });
        });
        assert!(out.starts_with(first), "{out}");
        assert!(!out.contains("b.example"));
        let out = edited(&out, |s| s.ssh.hosts.truncate(1));
        assert_eq!(out.matches("[[ssh.hosts]]").count(), 1);
        assert!(!out.contains("c.example"));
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
