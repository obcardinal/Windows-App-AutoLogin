//! User-scoped stdio registrations for the supported local MCP clients.
use crate::macos_mcp_clients::Provider;
use anyhow::{anyhow, bail, ensure, Context, Result};
use jsonc_parser::cst::{CstInputValue, CstNode, CstObject, CstObjectProp, CstRootNode};
use jsonc_parser::ParseOptions;
use std::collections::BTreeMap;
use std::fs::{self, DirBuilder, File, OpenOptions, TryLockError};
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tempfile::NamedTempFile;

pub(super) const INSTALLED_SERVER: &str = "windows-app-autologin";
pub(super) const PREVIEW_SERVER: &str = "windows-app-autologin-preview";

/// T3 runs the selected engine with its own or the user's shared MCP profile.
pub(crate) fn sync(
    settings: &crate::models::AppSettings,
    changed: &[Provider],
    installed: &[Provider],
) -> Vec<String> {
    let Some(home) = crate::user_paths::home_dir() else {
        return vec!["Could not locate your home directory.".into()];
    };
    let Ok(executable) = std::env::current_exe() else {
        return vec!["Could not locate Windows App AutoLogin.".into()];
    };
    let Some(command) = executable.to_str() else {
        return vec!["The executable path must be valid UTF-8.".into()];
    };
    let mut warnings = Vec::new();
    let mut targets = RegistrationTargets::default();
    let t3_changed = changed.contains(&Provider::T3Code);
    let mut preserve_shared = false;
    if installed.contains(&Provider::T3Code)
        && changed.iter().any(|client| *client != Provider::Hermes)
    {
        match crate::macos_t3_registration::profile_configs(&home) {
            Ok(profiles) => {
                for (engine, path) in profiles {
                    targets.add(engine, path, t3_changed, settings.mcp_t3_code_enabled);
                }
            }
            Err(error) => {
                warnings.push(format!("T3 Code: {error}"));
                // Only remove shared entries after establishing that T3 no longer needs them.
                preserve_shared = settings.mcp_t3_code_enabled;
            }
        }
    }
    for (client, path) in [
        (
            Provider::Codex,
            config_dir_override("CODEX_HOME")
                .unwrap_or_else(|| home.join(".codex"))
                .join("config.toml"),
        ),
        (Provider::Cursor, home.join(".cursor/mcp.json")),
        (
            Provider::ClaudeCode,
            config_dir_override("CLAUDE_CONFIG_DIR")
                .unwrap_or_else(|| home.clone())
                .join(".claude.json"),
        ),
    ] {
        let enabled = installed.contains(&client) && settings.mcp_client_enabled(client);
        targets.add(
            client,
            path,
            changed.contains(&client) && (enabled || !preserve_shared),
            enabled,
        );
    }
    if changed.contains(&Provider::Hermes) {
        match crate::macos_hermes_registration::config_path(&home) {
            Ok(path) => {
                let enabled = installed.contains(&Provider::Hermes) && settings.mcp_hermes_enabled;
                // Hermes Setup creates its default template only if config.yaml is absent.
                if enabled && !path.exists() {
                    warnings.push(
                        "Finish local Hermes setup, then reopen Integrations to connect it.".into(),
                    );
                } else {
                    targets.add(Provider::Hermes, path, true, enabled);
                }
            }
            Err(error) => warnings.push(format!("Hermes: {error}")),
        }
    }
    for ((client, _), target) in targets.0 {
        if target.changed {
            if let Err(error) = sync_at(
                client,
                &target.path,
                command,
                cfg!(feature = "native-ui-preview"),
                target.enabled,
            ) {
                warnings.push(format!("{}: {error}", client.title()));
            }
        }
    }
    warnings
}

#[derive(Default)]
struct RegistrationTargets(BTreeMap<(Provider, PathBuf), RegistrationTarget>);

struct RegistrationTarget {
    path: PathBuf,
    changed: bool,
    enabled: bool,
}

impl RegistrationTargets {
    fn add(&mut self, provider: Provider, path: PathBuf, changed: bool, enabled: bool) {
        // Two profiles can refer to the same dotfile via a symlink, including
        // a symlinked config directory before the dotfile is first created.
        let key = fs::canonicalize(&path)
            .ok()
            .or_else(|| {
                Some(
                    fs::canonicalize(path.parent()?)
                        .ok()?
                        .join(path.file_name()?),
                )
            })
            .unwrap_or_else(|| path.clone());
        let target = self.0.entry((provider, key)).or_insert(RegistrationTarget {
            path,
            changed: false,
            enabled: false,
        });
        target.changed |= changed;
        target.enabled |= enabled;
    }
}

fn config_dir_override(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

pub(super) fn sync_at(
    provider: Provider,
    config: &Path,
    command: &str,
    preview: bool,
    enabled: bool,
) -> Result<()> {
    update_file(provider, config, enabled, |source| match provider {
        Provider::T3Code => bail!("T3 Code requires an engine profile."),
        Provider::Hermes => {
            crate::macos_hermes_registration::edit_registration(source, command, preview, enabled)
        }
        Provider::Codex => {
            crate::macos_codex_registration::edit_registration(source, command, preview, enabled)
        }
        Provider::Cursor | Provider::ClaudeCode => {
            edit_json_registration(source, provider, command, preview, enabled)
        }
    })
}

fn update_file(
    provider: Provider,
    config: &Path,
    enabled: bool,
    edit: impl Fn(&str) -> Result<Option<String>>,
) -> Result<()> {
    let home = config
        .parent()
        .context("Missing client configuration directory.")?;
    if enabled {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(home)
            .context("Could not create the client configuration directory.")?;
    }
    let directory = match File::open(home) {
        Err(err) if !enabled && err.kind() == ErrorKind::NotFound => return Ok(()),
        result => result.context("Could not open the client configuration directory.")?,
    };
    // Serialize the installed and preview applications without leaving a lock file
    // in the user's configuration. Editors outside AutoLogin can still change it.
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        match directory.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(TryLockError::WouldBlock) => bail!("The client configuration is busy. Try again."),
            Err(TryLockError::Error(err)) => {
                return Err(err).context("Could not lock the client configuration directory.")
            }
        }
    }

    for _ in 0..3 {
        let path = match fs::symlink_metadata(config) {
            Ok(meta) if meta.is_symlink() => fs::canonicalize(config)
                .context("The client configuration symlink could not be resolved.")?,
            Err(err) if err.kind() != ErrorKind::NotFound => return Err(err.into()),
            _ => config.to_owned(),
        };
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(&path)
        {
            Ok(file) => Some(file),
            Err(err) if err.kind() == ErrorKind::NotFound => None,
            Err(err) => return Err(err).context("Could not read the client configuration."),
        };
        let mut original = String::new();
        if let Some(mut file) = file.as_ref() {
            ensure!(
                file.metadata()?.is_file(),
                "The client configuration must be a regular file."
            );
            file.read_to_string(&mut original)
                .context("Could not read the client configuration.")?;
        }
        let Some(updated) = edit(&original)? else {
            return Ok(());
        };
        let parent = path
            .parent()
            .context("Missing client configuration directory.")?;
        let mut temp = NamedTempFile::new_in(parent)
            .context("Could not create a temporary file in the client configuration directory.")?;
        temp.write_all(updated.as_bytes())
            .context("Could not save the client configuration.")?;
        if let Some(file) = &file {
            // Preserve access restrictions, ACLs and extended attributes when replacing a dotfile.
            let copied = unsafe {
                libc::fcopyfile(
                    file.as_raw_fd(),
                    temp.as_raw_fd(),
                    std::ptr::null_mut(),
                    libc::COPYFILE_ACL | libc::COPYFILE_XATTR,
                )
            };
            if copied != 0 {
                return Err(std::io::Error::last_os_error())
                    .context("Could not preserve client configuration permissions.");
            }
            temp.as_file()
                .set_permissions(file.metadata()?.permissions())?;
        }
        temp.as_file()
            .sync_all()
            .context("Could not save the client configuration.")?;
        // Claude Code updates account and project state in this same file, using
        // a sibling mkdir lock. Hold its lock across the final compare and rename.
        let _claude_lock = (provider == Provider::ClaudeCode)
            .then(|| ClaudeConfigLock::acquire(config))
            .transpose()?;
        if file.is_none() {
            match temp.persist_noclobber(&path) {
                Err(err) if err.error.kind() == ErrorKind::AlreadyExists => continue,
                result => {
                    result.context("Could not create the client configuration.")?;
                }
            }
        } else {
            // Rebase if a client or a text editor saved the file during the edit.
            if fs::read(&path).ok().as_deref() != Some(original.as_bytes()) {
                continue;
            }
            temp.persist(&path)
                .context("Could not save the client configuration.")?;
        }
        return Ok(());
    }
    bail!("client configuration changed while saving. Try again.")
}

struct ClaudeConfigLock(PathBuf);

impl ClaudeConfigLock {
    fn acquire(config: &Path) -> Result<Self> {
        let path = config.with_added_extension("lock");
        let deadline = Instant::now() + Duration::from_millis(500);
        loop {
            match DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    if Instant::now() >= deadline {
                        bail!("Claude Code is updating its configuration. Try again.")
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(error) => {
                    return Err(error).context("Could not lock the Claude Code configuration.")
                }
            }
        }
    }
}

impl Drop for ClaudeConfigLock {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

fn edit_json_registration(
    source: &str,
    provider: Provider,
    command: &str,
    preview: bool,
    enabled: bool,
) -> Result<Option<String>> {
    let cursor = provider == Provider::Cursor;
    let options = ParseOptions {
        allow_comments: cursor,
        allow_trailing_commas: cursor,
        allow_loose_object_property_names: false,
        allow_missing_commas: false,
        allow_single_quoted_strings: false,
        allow_hexadecimal_numbers: false,
        allow_unary_plus_numbers: false,
        allow_bare_decimal_point_numbers: false,
        allow_non_finite_numbers: false,
        allow_extended_string_escapes: false,
    };
    // These files can contain private information. Never surface parser snippets.
    let doc = CstRootNode::parse(source, &options)
        .map_err(|_| anyhow!("The {} configuration is not valid JSON.", provider.title()))?;
    let root = doc
        .object_value_or_create()
        .context("Expected an object in the client configuration.")?;
    let existing = unique_property(&root, "mcpServers")?;
    if !enabled && existing.is_none() {
        return Ok(None);
    }
    let servers = root
        .object_value_or_create("mcpServers")
        .context("The mcpServers setting must be an object.")?;
    let name = if preview {
        PREVIEW_SERVER
    } else {
        INSTALLED_SERVER
    };
    let mut entry = unique_property(&servers, name)?;
    let legacy = if preview {
        unique_property(&servers, INSTALLED_SERVER)?
            .filter(|prop| owned_json(prop, command, provider))
    } else {
        None
    };
    let owned = entry
        .as_ref()
        .is_some_and(|prop| owned_json(prop, command, provider));
    if enabled && entry.is_some() && !owned {
        bail!(
            "The {} MCP name {name} is already in use.",
            provider.title()
        );
    }

    if let Some(old) = &legacy {
        if enabled && entry.is_none() {
            old.name()
                .and_then(|n| n.as_string_lit())
                .context("Invalid MCP name.")?
                .set_raw_value(serde_json::to_string(name)?);
            entry = Some(old.clone());
        } else {
            old.clone().remove();
        }
    }
    if enabled {
        let args = ["--mcp", "--client", provider.key()];
        let args_value = CstInputValue::Array(args.map(CstInputValue::from).into());
        if let Some(prop) = entry {
            let args = prop
                .object_value()
                .and_then(|v| v.get("args"))
                .context("Missing stdio arguments.")?;
            if args.array_value().is_some_and(|v| v.elements().len() == 1) {
                args.set_value(args_value);
            } else if legacy.is_none() {
                return Ok(None);
            }
        } else {
            let server = CstInputValue::Object(vec![
                ("type".into(), "stdio".into()),
                ("command".into(), command.into()),
                ("args".into(), args_value),
            ]);
            servers.append(name, server);
        }
    } else if owned {
        entry.unwrap().remove();
    } else if legacy.is_none() {
        return Ok(None);
    }
    Ok(Some(doc.to_string()))
}

fn unique_property(object: &CstObject, key: &str) -> Result<Option<CstObjectProp>> {
    let mut matches = object
        .properties()
        .into_iter()
        .filter(|prop| prop.decoded_name().as_deref() == Some(key));
    let found = matches.next();
    ensure!(
        matches.next().is_none(),
        "Duplicate MCP configuration key {key}."
    );
    Ok(found)
}

fn decoded_string(node: CstNode) -> Option<String> {
    node.as_string_lit()?.decoded_value().ok()
}

fn owned_json(property: &CstObjectProp, command: &str, provider: Provider) -> bool {
    let Some(server) = property.object_value() else {
        return false;
    };
    let get = |key| {
        unique_property(&server, key)
            .ok()
            .flatten()
            .and_then(|p| p.value())
    };
    if server.get("url").is_some()
        || (server.get("type").is_some()
            && get("type").and_then(decoded_string).as_deref() != Some("stdio"))
        || get("command").and_then(decoded_string).as_deref() != Some(command)
    {
        return false;
    }
    let Some(args) = get("args").and_then(|v| v.as_array()) else {
        return false;
    };
    let args = args
        .elements()
        .into_iter()
        .map(decoded_string)
        .collect::<Option<Vec<_>>>();
    args.is_some_and(|args| args == ["--mcp"] || args == ["--mcp", "--client", provider.key()])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn a_shared_t3_profile_is_registered_once_while_either_client_uses_it() {
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("engine");
        fs::create_dir(&profile).unwrap();
        let alias = root.path().join("t3-profile");
        std::os::unix::fs::symlink(&profile, &alias).unwrap();
        for direct in [true, false] {
            for t3 in [true, false] {
                for t3_changed in [true, false] {
                    let mut targets = RegistrationTargets::default();
                    targets.add(Provider::Codex, profile.join("config.toml"), !t3_changed, direct);
                    targets.add(Provider::Codex, alias.join("config.toml"), t3_changed, t3);
                    assert_eq!(targets.0.len(), 1);
                    let (_, target) = targets.0.pop_first().unwrap();
                    assert!(target.changed);
                    assert_eq!(target.enabled, direct || t3);
                }
            }
        }
    }

    const REVIEW: &str = "/Review/Windows App AutoLogin.app/Contents/MacOS/windows-app-autologin";

    #[test]
    fn cursor_jsonc_preserves_comments_options_other_servers_and_jsonc_format() {
        let config = r#"{
    // User preferences
    "mcpServers": {
        "another": { "command": "other", "env": { "EXAMPLE": "example" } }, // keep
    },
}"#;
        let extra = edit_json_registration(config, Provider::Cursor, REVIEW, true, true)
            .unwrap()
            .unwrap();
        assert!(extra.contains("// User preferences"));
        assert!(extra.contains(
            r#""another": { "command": "other", "env": { "EXAMPLE": "example" } }, // keep"#
        ));
        assert!(
            edit_json_registration(&extra, Provider::Cursor, REVIEW, true, true)
                .unwrap()
                .is_none()
        );
        let cleared = edit_json_registration(&extra, Provider::Cursor, REVIEW, true, false)
            .unwrap()
            .unwrap();
        assert!(!cleared.contains(PREVIEW_SERVER));
        assert!(
            cleared.contains("// User preferences")
                && cleared.contains("// keep")
                && cleared.contains("another")
        );
    }

    #[test]
    fn claude_edits_only_user_scope_and_migrates_an_untagged_entry_in_place() {
        let source = json!({
            "projects": {"/work": {"mcpServers": {"other": {"type":"sse","url":"https://example.test"}}}},
            "mcpServers": {INSTALLED_SERVER: {"command":REVIEW,"args":["--mcp"],"env":{"PREF":"value"}}},
            "additionalState": [true,1,"other"]
        });
        let result = edit_json_registration(
            &source.to_string(),
            Provider::ClaudeCode,
            REVIEW,
            true,
            true,
        )
        .unwrap()
        .unwrap();
        let data: Value = serde_json::from_str(&result).unwrap();
        assert_eq!(data["projects"], source["projects"]);
        assert_eq!(data["additionalState"], source["additionalState"]);
        assert_eq!(
            data["mcpServers"][PREVIEW_SERVER]["args"],
            json!(["--mcp", "--client", "claude-code"])
        );
        assert_eq!(
            data["mcpServers"][PREVIEW_SERVER]["env"],
            json!({"PREF":"value"})
        );
        assert!(data["mcpServers"].get(INSTALLED_SERVER).is_none());
        assert!(
            edit_json_registration(&result, Provider::ClaudeCode, REVIEW, true, true)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn claude_saves_are_rebased_after_the_clients_own_write_lock_is_released() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join(".claude.json");
        fs::write(&config, "{}").unwrap();
        let lock = ClaudeConfigLock::acquire(&config).unwrap();
        let error = sync_at(Provider::ClaudeCode, &config, REVIEW, true, true).unwrap_err();
        assert!(error.to_string().contains("updating"));
        assert_eq!(fs::read(&config).unwrap(), b"{}");
        std::thread::scope(|scope| {
            let registration =
                scope.spawn(|| sync_at(Provider::ClaudeCode, &config, REVIEW, true, true));
            fs::write(&config, r#"{"additionalState":42}"#).unwrap();
            drop(lock);
            registration.join().unwrap().unwrap();
        });
        let data: Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
        assert_eq!(data["additionalState"], 42);
        assert_eq!(data["mcpServers"][PREVIEW_SERVER]["command"], REVIEW);
        assert!(!config.with_added_extension("lock").exists());
    }

    #[test]
    fn invalid_json_or_conflicting_entries_are_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join(".claude.json");
        for input in [
            r#"{"mcpServers":42}"#,
            r#"{"mcpServers":{},"mcpServers":{}}"#,
            r#"{"private":"test sample",}"#,
            r#"{"mcpServers":{"windows-app-autologin":{"command":"other","args":["--mcp"]}}}"#,
        ] {
            fs::write(&config, input).unwrap();
            let e = sync_at(Provider::ClaudeCode, &config, REVIEW, false, true).unwrap_err();
            assert!(!e.to_string().contains("test sample"));
            let _ = sync_at(Provider::ClaudeCode, &config, REVIEW, false, false);
            assert_eq!(fs::read_to_string(&config).unwrap(), input);
        }
    }

    #[test]
    fn fresh_clients_register_their_tagged_server_and_can_remove_only_their_own_copy() {
        let dir = tempfile::tempdir().unwrap();
        for (provider, file) in [
            (Provider::ClaudeCode, ".claude.json"),
            (Provider::Cursor, ".cursor/mcp.json"),
        ] {
            let config = dir.path().join(file);
            sync_at(provider, &config, REVIEW, false, false).unwrap();
            assert!(!config.exists());
            let app =
                "/Applications/Windows App AutoLogin.app/Contents/MacOS/windows-app-autologin";
            sync_at(provider, &config, app, false, true).unwrap();
            sync_at(provider, &config, REVIEW, true, true).unwrap();
            let data: Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
            for (name, path) in [(INSTALLED_SERVER, app), (PREVIEW_SERVER, REVIEW)] {
                assert_eq!(
                    data["mcpServers"][name],
                    json!({"type":"stdio","command":path,"args":["--mcp","--client",provider.key()]})
                );
            }
            sync_at(provider, &config, REVIEW, true, false).unwrap();
            let data: Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
            assert!(data["mcpServers"].get(PREVIEW_SERVER).is_none());
            assert_eq!(data["mcpServers"][INSTALLED_SERVER]["command"], app);
        }
    }
}
