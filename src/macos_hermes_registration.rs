//! Manage the stdio entry in the local Hermes Agent profile's config.yaml.
use crate::macos_client_registration::{INSTALLED_SERVER, PREVIEW_SERVER};
use anyhow::{anyhow, ensure, Context, Result};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use yaml_edit::anchor_resolution::{AnchorRegistry, MappingMergedExt};
use yaml_edit::{Mapping, MappingEntry, Sequence, YamlFile};

const SECTION: &str = "mcp_servers";
const ARGS: [&str; 3] = ["--mcp", "--client", "hermes"];

pub(super) fn config_path(home: &Path) -> Result<PathBuf> {
    let location = std::env::var("HERMES_HOME").unwrap_or_default();
    let suffix = std::env::var("HERMES_DATA_DIR_SUFFIX").unwrap_or_default();
    let location = location.trim();
    let configured = Path::new(location);
    let config_home = if location.is_empty() {
        home.join(format!(".hermes{suffix}"))
    } else if let Ok(rest) = configured.strip_prefix("~") {
        home.join(rest)
    } else if let Ok(rest) = configured
        .strip_prefix("$HOME")
        .or_else(|_| configured.strip_prefix("${HOME}"))
    {
        home.join(rest)
    } else {
        ensure!(
            configured.is_absolute(),
            "Hermes requires an absolute configuration path."
        );
        configured.to_owned()
    };
    active_config(&config_home)
}

fn active_config(config_home: &Path) -> Result<PathBuf> {
    let default = config_home.join("config.yaml");
    // Hermes gives an explicit HERMES_HOME pointing at a named profile priority over the sticky selection.
    if config_home
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|parent| parent == "profiles")
    {
        return Ok(default);
    }
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(config_home.join("active_profile"))
    {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(default),
        Err(error) => return Err(error).context("Could not read the active Hermes profile."),
    };
    ensure!(
        file.metadata()?.is_file(),
        "Expected an active Hermes profile file."
    );
    let mut name = String::new();
    file.take(256)
        .read_to_string(&mut name)
        .context("Invalid active Hermes profile.")?;
    let name = name
        .trim_start_matches('\u{feff}')
        .trim()
        .to_ascii_lowercase();
    if name.is_empty() || name == "default" {
        return Ok(default);
    }
    ensure!(
        name.len() <= 64
            && name.as_bytes()[0].is_ascii_alphanumeric()
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')),
        "Invalid active Hermes profile name."
    );
    let profiles = config_home.join("profiles");
    let profile = profiles.join(&name);
    let has_identity = [
        "config.yaml",
        ".env",
        "SOUL.md",
        "profile.yaml",
        "auth.json",
        "state.db",
    ]
    .iter()
    .any(|marker| {
        fs::symlink_metadata(profile.join(marker)).is_ok_and(|m| m.is_file() || m.is_symlink())
    });
    ensure!(
        has_identity && !profiles.join(".deleted").join(name).exists(),
        "The active Hermes profile no longer exists."
    );
    Ok(profile.join("config.yaml"))
}

pub(super) fn edit_registration(
    source: &str,
    command: &str,
    preview: bool,
    enabled: bool,
) -> Result<Option<String>> {
    // Parser diagnostics may contain adjacent API keys in this profile.
    let file: YamlFile = source
        .parse()
        .map_err(|_| anyhow!("Invalid Hermes YAML configuration."))?;
    ensure!(
        file.documents().count() <= 1,
        "Expected one Hermes configuration document."
    );
    let root = file.document().and_then(|document| document.as_mapping());
    let section = root
        .as_ref()
        .map(|root| explicit_entry(&file, root, SECTION, enabled))
        .transpose()?
        .flatten()
        .and_then(|entry| entry.value_node());
    // Hermes accepts a missing or null section as an empty collection.
    let section = section.filter(|node| !node.as_scalar().is_some_and(|s| s.is_null()));
    let name = if preview {
        PREVIEW_SERVER
    } else {
        INSTALLED_SERVER
    };
    if let Some(node) = section {
        let servers = node
            .as_mapping()
            .context("Hermes mcp_servers must be a mapping.")?;
        let existing = explicit_entry(&file, servers, name, enabled)?;
        if let Some(entry) = existing {
            let server = entry
                .value_node()
                .and_then(|node| node.as_mapping().cloned());
            let Some(server) = server.filter(|server| owned(server, command)) else {
                ensure!(!enabled, "The Hermes MCP name {name} is already in use.");
                return Ok(None);
            };
            if enabled {
                let state = unique(&server, "enabled")?;
                if state.is_none_or(|entry| {
                    entry
                        .value_node()
                        .and_then(|node| node.as_scalar().and_then(|s| s.as_bool()))
                        == Some(true)
                }) {
                    return Ok(None);
                }
                server.set("enabled", true);
            } else {
                servers.remove(name);
            }
        } else if enabled {
            servers.set(name, registration(command));
        } else {
            return Ok(None);
        }
    } else if enabled {
        let servers = Mapping::new();
        servers.set(name, registration(command));
        ensure!(
            file.set(SECTION, servers),
            "The Hermes configuration must be a mapping."
        );
    } else {
        return Ok(None);
    }
    Ok(Some(file.to_string()))
}

// Writing a new explicit key over one inherited from an anchor could mask unrelated servers.
fn explicit_entry(
    file: &YamlFile,
    mapping: &Mapping,
    key: &str,
    enabled: bool,
) -> Result<Option<MappingEntry>> {
    let entry = unique(mapping, key)?;
    if enabled && entry.is_none() && mapping.contains_key("<<") {
        let document = file
            .document()
            .context("Missing Hermes configuration document.")?;
        let anchors = AnchorRegistry::from_document(&document);
        let merged = mapping
            .merged(&anchors)
            .map_err(|_| anyhow!("Invalid Hermes configuration merge."))?;
        ensure!(
            !merged.contains_key(key),
            "The Hermes configuration key {key} is inherited from an anchor."
        );
    }
    Ok(entry)
}

fn registration(command: &str) -> Mapping {
    let entry = Mapping::new();
    entry.set("command", command);
    let args = Sequence::new_flow();
    for arg in ARGS {
        args.push(arg);
    }
    entry.set("args", args);
    entry
}

fn unique(mapping: &Mapping, key: &str) -> Result<Option<MappingEntry>> {
    let mut entries = mapping.find_all_entries_by_key(key);
    let found = entries.next();
    ensure!(
        entries.next().is_none(),
        "Duplicate Hermes configuration key {key}."
    );
    Ok(found)
}

fn owned(server: &Mapping, command: &str) -> bool {
    if server.contains_key("url") || server.contains_key("<<") {
        return false;
    }
    let field = |key| {
        unique(server, key)
            .ok()
            .flatten()
            .and_then(|entry| entry.value_node())
    };
    if field("command")
        .and_then(|v| v.as_scalar().map(|scalar| scalar.as_string()))
        .as_deref()
        != Some(command)
    {
        return false;
    }
    field("args")
        .and_then(|v| v.as_sequence().cloned())
        .is_some_and(|sequence| {
            sequence
                .values()
                .map(|v| v.as_scalar().map(|s| s.as_string()))
                .eq(ARGS.map(|s| Some(s.to_owned())))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    const APP: &str =
        "/Applications/Windows App AutoLogin.app/Contents/MacOS/windows-app-autologin";
    const PREVIEW: &str =
        "/tmp/review: #2/Windows App AutoLogin.app/Contents/MacOS/windows-app-autologin";

    #[test]
    fn resolves_default_selected_and_pinned_profiles_without_recreating_deleted_ones() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(active_config(root).unwrap(), root.join("config.yaml"));
        let selection = root.join("active_profile");
        fs::write(&selection, "\u{feff}Personal-1\n").unwrap();
        assert!(active_config(root).is_err());
        let profile = root.join("profiles/personal-1");
        fs::create_dir_all(&profile).unwrap();
        fs::write(profile.join(".env"), "").unwrap();
        assert_eq!(active_config(root).unwrap(), profile.join("config.yaml"));
        fs::write(profile.join("active_profile"), "other").unwrap();
        assert_eq!(
            active_config(&profile).unwrap(),
            profile.join("config.yaml")
        );
        fs::create_dir(root.join("profiles/.deleted")).unwrap();
        fs::write(root.join("profiles/.deleted/personal-1"), "deleted\n").unwrap();
        assert!(active_config(root).is_err());
        fs::write(&selection, "../other").unwrap();
        assert!(active_config(root).is_err());
        fs::write(&selection, "default\n").unwrap();
        assert_eq!(active_config(root).unwrap(), root.join("config.yaml"));
    }

    #[test]
    fn reactivates_its_own_disabled_registration_but_keeps_user_tool_selection() {
        let original = format!("mcp_servers:\n  {INSTALLED_SERVER}:\n    command: '{APP}'\n    args: [--mcp, --client, hermes]\n    enabled: false # status\n    tools: {{include: [list_accounts]}}\n");
        let updated = edit_registration(&original, APP, false, true)
            .unwrap()
            .unwrap();
        assert_eq!(updated, original.replace("enabled: false", "enabled: true"));
        assert!(edit_registration(&updated, APP, false, true)
            .unwrap()
            .is_none());
    }

    #[test]
    fn register_and_remove_preserves_comments_other_servers_and_independent_copies() {
        let source = "# user preferences\nmodel: 'example' # preserve\nmcp_servers:\n  custom: { command: /bin/example, args: [] } # keep\nother: [a, b]\n";
        let installed = edit_registration(source, APP, false, true)
            .unwrap()
            .unwrap();
        let both = edit_registration(&installed, PREVIEW, true, true)
            .unwrap()
            .unwrap();
        for (command, preview) in [(APP, false), (PREVIEW, true)] {
            assert!(edit_registration(&both, command, preview, true)
                .unwrap()
                .is_none());
        }
        let removed = edit_registration(&both, PREVIEW, true, false)
            .unwrap()
            .unwrap();
        assert_eq!(removed, installed);
        assert!(edit_registration(&removed, PREVIEW, true, false)
            .unwrap()
            .is_none());
        assert_eq!(
            edit_registration(&removed, APP, false, false)
                .unwrap()
                .unwrap(),
            source
        );
    }

    #[test]
    fn respects_foreign_entries_checks_syntax_and_redacts_parse_errors() {
        for source in [
            "mcp_servers: {windows-app-autologin: {command: other, args: [--mcp]}}",
            "mcp_servers:\n  windows-app-autologin: {}\n  'windows-app-autologin': {}",
            "mcp_servers: {}\n'mcp_servers': {}",
            "mcp_servers: [not, a, mapping]",
            "defaults: &defaults {mcp_servers: {user: {command: example}}}\n<<: *defaults",
            "defaults: &defaults {windows-app-autologin: {command: example}}\nmcp_servers: {<<: *defaults}",
            "mcp_servers: [private value",
            "a: 1\n---\nb: 2",
            "- some\n- list",
        ] {
            let error = edit_registration(source, APP, false, true).unwrap_err();
            assert!(!error.to_string().contains("private value"));
            assert!(edit_registration(source, APP, false, false)
                .ok()
                .flatten()
                .is_none());
        }
    }

    #[test]
    fn supports_empty_commented_and_flow_style_configs() {
        for source in [
            "",
            "# first launch\n",
            "{}",
            "{mcp_servers: {}}",
            "mcp_servers:",
            "mcp_servers: null",
            "---\nmcp_servers: {}\n...\n",
        ] {
            assert!(edit_registration(source, APP, false, false)
                .unwrap()
                .is_none());
            let saved = edit_registration(source, APP, false, true)
                .unwrap()
                .unwrap();
            assert!(
                edit_registration(&saved, APP, false, true)
                    .unwrap()
                    .is_none(),
                "{saved}"
            );
            let cleared = edit_registration(&saved, APP, false, false)
                .unwrap()
                .unwrap();
            assert!(!cleared.contains(APP));
        }
    }
}
