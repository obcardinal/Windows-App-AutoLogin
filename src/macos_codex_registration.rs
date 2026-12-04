//! Format-preserving edits to user-level Codex TOML.
use crate::macos_client_registration::{INSTALLED_SERVER, PREVIEW_SERVER};
use anyhow::{anyhow, bail, Context, Result};
use toml_edit::{value, Array, DocumentMut, Item, Table};

const ARGS: [&str; 3] = ["--mcp", "--client", "codex"];
fn owned(entry: &Item, command: &str) -> bool {
    let args = entry.get("args").and_then(Item::as_array);
    entry.get("command").and_then(Item::as_str) == Some(command)
        && args.is_some_and(|args| {
            args.iter()
                .map(toml_edit::Value::as_str)
                .eq([Some("--mcp")])
                || args.iter().map(toml_edit::Value::as_str).eq(ARGS.map(Some))
        })
        && entry.get("url").is_none()
}

pub(super) fn edit_registration(
    source: &str,
    command: &str,
    preview: bool,
    enabled: bool,
) -> Result<Option<String>> {
    // A parse error can quote auth tokens or environment values from the user's file.
    let mut doc = source
        .parse::<DocumentMut>()
        .map_err(|_| anyhow!("The Codex config.toml contains invalid TOML."))?;
    if !doc.contains_key("mcp_servers") {
        if !enabled {
            return Ok(None);
        }
        let mut servers = Table::new();
        servers.set_implicit(true);
        doc.insert("mcp_servers", Item::Table(servers));
    }
    let servers = doc["mcp_servers"]
        .as_table_like_mut()
        .context("The mcp_servers setting in Codex must be a table.")?;
    let name = if preview {
        PREVIEW_SERVER
    } else {
        INSTALLED_SERVER
    };
    let matching = servers.get(name).is_some_and(|entry| owned(entry, command));
    let legacy = preview
        && servers
            .get(INSTALLED_SERVER)
            .is_some_and(|entry| owned(entry, command));
    if enabled && servers.contains_key(name) && !matching {
        bail!("The Codex MCP name {name} is already used by another command.");
    }
    let migrated = if legacy {
        servers.remove(INSTALLED_SERVER)
    } else {
        None
    };
    if enabled {
        if !matching {
            let entry = migrated.unwrap_or_else(|| {
                let mut server = Table::new();
                server.insert("command", value(command));
                server.insert("args", value(Array::from_iter(ARGS)));
                Item::Table(server)
            });
            servers.insert(name, entry);
        }
        let server = servers
            .get_mut(name)
            .and_then(Item::as_table_like_mut)
            .context("The Codex MCP entry must be a table.")?;
        let tag_required = server
            .get("args")
            .and_then(Item::as_array)
            .is_some_and(|args| args.len() == 1);
        if tag_required {
            server.insert("args", value(Array::from_iter(ARGS)));
        }
        if server.get("enabled").and_then(Item::as_bool) == Some(false) {
            server.insert("enabled", value(true));
        } else if matching && !legacy && !tag_required {
            return Ok(None);
        }
    } else if matching {
        servers.remove(name);
    } else if !legacy {
        return Ok(None);
    }
    Ok(Some(doc.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macos_mcp_clients::Provider;
    use std::fs::File;
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
    use std::{fs, path::Path};

    fn sync_at(home: &Path, executable: &Path, preview: bool, enabled: bool) -> Result<()> {
        crate::macos_client_registration::sync_at(
            Provider::Codex,
            &home.join("config.toml"),
            executable.to_str().unwrap(),
            preview,
            enabled,
        )
    }

    const APP: &str =
        "/Applications/Windows App AutoLogin.app/Contents/MacOS/windows-app-autologin";
    const REVIEW: &str =
        "/path with spaces/preview/Windows App AutoLogin.app/Contents/MacOS/windows-app-autologin";

    #[test]
    fn both_copies_coexist_and_each_removes_only_its_entry() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("config.toml");
        let text = "# My Codex settings\n[projects.'/work']\ntrust_level = 'trusted'\n\n[mcp_servers.other] # keep\ncommand = 'tool'\ndisabled_tools = ['write']\n";
        fs::write(&file, text).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        std::thread::scope(|scope| {
            for (exe, preview) in [(APP, false), (REVIEW, true)] {
                let home = home.path();
                scope.spawn(move || sync_at(home, Path::new(exe), preview, true).unwrap());
            }
        });
        let config = fs::read_to_string(&file).unwrap();
        assert!(config.contains(text));
        let doc = config.parse::<DocumentMut>().unwrap();
        assert!(owned(&doc["mcp_servers"][PREVIEW_SERVER], REVIEW));
        assert!(owned(&doc["mcp_servers"][INSTALLED_SERVER], APP));
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o777, 0o640);
        let inode = fs::metadata(&file).unwrap().ino();
        sync_at(home.path(), Path::new(APP), false, true).unwrap();
        assert_eq!(fs::metadata(&file).unwrap().ino(), inode);
        sync_at(home.path(), Path::new(REVIEW), true, false).unwrap();
        let doc = fs::read_to_string(&file)
            .unwrap()
            .parse::<DocumentMut>()
            .unwrap();
        assert!(doc["mcp_servers"].get(PREVIEW_SERVER).is_none());
        assert!(owned(&doc["mcp_servers"][INSTALLED_SERVER], APP));
        sync_at(home.path(), Path::new(APP), false, false).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), text);
    }

    #[test]
    fn legacy_preview_registration_moves_with_its_options_and_handles_inline_tables() {
        let legacy = format!("mcp_servers = {{ {INSTALLED_SERVER} = {{ command = '{REVIEW}', args = ['--mcp'], enabled = false, startup_timeout_sec = 120 }} }}");
        let migrated = edit_registration(&legacy, REVIEW, true, true)
            .unwrap()
            .unwrap();
        let doc = migrated.parse::<DocumentMut>().unwrap();
        assert!(doc["mcp_servers"].get(INSTALLED_SERVER).is_none());
        let preview = &doc["mcp_servers"][PREVIEW_SERVER];
        assert!(owned(preview, REVIEW));
        assert_eq!(preview["startup_timeout_sec"].as_integer(), Some(120));
        assert_eq!(preview["enabled"].as_bool(), Some(true));
        assert!(edit_registration(&migrated, REVIEW, true, true)
            .unwrap()
            .is_none());
        let clean = edit_registration(&legacy, REVIEW, true, false)
            .unwrap()
            .unwrap();
        assert!(clean.parse::<DocumentMut>().unwrap()["mcp_servers"]
            .as_table_like()
            .unwrap()
            .is_empty());
    }

    #[test]
    fn foreign_reserved_entries_and_invalid_config_stay_intact() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("config.toml");
        for text in [
            format!("[mcp_servers.{INSTALLED_SERVER}]\nurl = 'https://other.invalid'\n"),
            format!("[mcp_servers.{INSTALLED_SERVER}]\ncommand = '{APP}'\nargs = ['--other']\n"),
            "confidential-test-marker = [".to_owned(),
        ] {
            fs::write(&path, &text).unwrap();
            let err = sync_at(home.path(), Path::new(APP), false, true).unwrap_err();
            assert!(!format!("{err:#}").contains("confidential-test-marker"));
            let _ = sync_at(home.path(), Path::new(APP), false, false);
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
        }
    }

    #[test]
    fn inserts_into_an_existing_inline_server_map_and_recognizes_lock_contention() {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join("config.toml");
        let source = "mcp_servers = { other = { command = 'other' } } # preserved\n";
        fs::write(&config, source).unwrap();
        let lock = File::open(home.path()).unwrap();
        lock.lock().unwrap();
        let error = sync_at(home.path(), Path::new(APP), false, true).unwrap_err();
        assert!(error.to_string().contains("busy"));
        assert_eq!(fs::read_to_string(&config).unwrap(), source);
        drop(lock);
        sync_at(home.path(), Path::new(APP), false, true).unwrap();
        let saved = fs::read_to_string(&config).unwrap();
        assert!(saved.contains("# preserved"));
        let doc = saved.parse::<DocumentMut>().unwrap();
        assert!(owned(&doc["mcp_servers"][INSTALLED_SERVER], APP));
        assert_eq!(
            doc["mcp_servers"]["other"]["command"].as_str(),
            Some("other")
        );
    }

    #[test]
    fn creates_new_private_config_when_enabled_and_preserves_a_dotfile_symlink() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join(".codex");
        let path = home.join("config.toml");
        sync_at(&home, Path::new(APP), false, false).unwrap();
        assert!(!home.exists());
        sync_at(&home, Path::new(APP), false, true).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o077, 0);
        let target = root.path().join("dotfiles.toml");
        fs::rename(&path, &target).unwrap();
        symlink(&target, &path).unwrap();
        sync_at(&home, Path::new(APP), false, false).unwrap();
        assert!(fs::symlink_metadata(&path).unwrap().is_symlink());
        assert!(!fs::read_to_string(target)
            .unwrap()
            .contains(INSTALLED_SERVER));
    }
}
