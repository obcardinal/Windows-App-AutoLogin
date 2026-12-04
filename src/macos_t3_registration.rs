//! T3 Code starts local provider runtimes with their own user-scoped MCP configurations.
use crate::macos_mcp_clients::Provider;
use anyhow::{anyhow, ensure, Context, Result};
use jsonc_parser::{parse_to_value, JsonArray, JsonObject, JsonValue, ParseOptions};
use std::fs::OpenOptions;
use std::io::{ErrorKind, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub(super) fn profile_configs(home: &Path) -> Result<Vec<(Provider, PathBuf)>> {
    let t3_home = std::env::var_os("T3CODE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".t3"));
    read_profiles(home, &t3_home.join("userdata/settings.json"))
}

fn read_profiles(home: &Path, settings: &Path) -> Result<Vec<(Provider, PathBuf)>> {
    // Built-in instances exist before T3's first launch. Cursor uses its user's MCP file
    // even when a project has its own entries; Codex shadow homes share config.toml.
    let mut profiles = vec![
        (Provider::Codex, home.join(".codex/config.toml")),
        (Provider::Cursor, home.join(".cursor/mcp.json")),
        (Provider::ClaudeCode, home.join(".claude.json")),
    ];
    let mut file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(settings)
    {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(profiles),
        result => result.context("Could not read T3 Code settings.")?,
    };
    ensure!(
        file.metadata()?.is_file(),
        "Expected a T3 Code settings file."
    );
    let mut source = String::new();
    file.read_to_string(&mut source)
        .context("Could not read T3 Code settings.")?;
    // T3 permits JSON comments and trailing commas. Parser diagnostics can include private
    // environment settings, so surface a short error instead of the source fragment.
    let options = ParseOptions {
        allow_comments: true,
        allow_trailing_commas: true,
        allow_loose_object_property_names: false,
        allow_missing_commas: false,
        allow_single_quoted_strings: false,
        allow_hexadecimal_numbers: false,
        allow_unary_plus_numbers: false,
        allow_bare_decimal_point_numbers: false,
        allow_non_finite_numbers: false,
        allow_extended_string_escapes: false,
    };
    let Some(JsonValue::Object(mut settings)) =
        parse_to_value(&source, &options).map_err(|_| anyhow!("Invalid T3 Code settings."))?
    else {
        anyhow::bail!("Expected an object in T3 Code settings.");
    };
    let mut legacy = settings
        .take_object("providers")
        .map(JsonObject::take_inner)
        .unwrap_or_default();
    for (id, value) in settings
        .take_object("providerInstances")
        .into_iter()
        .flatten()
    {
        // T3 migrates a legacy provider only if its default instance is missing.
        legacy.remove(&id);
        if let JsonValue::Object(instance) = value {
            if let Some(driver) = instance.get_string("driver") {
                add_profile(
                    &mut profiles,
                    home,
                    driver,
                    instance.get_object("config"),
                    instance.get_array("environment"),
                );
            }
        }
    }
    for (driver, value) in legacy {
        if let JsonValue::Object(config) = value {
            add_profile(&mut profiles, home, &driver, Some(&config), None);
        }
    }
    Ok(profiles)
}

fn add_profile(
    profiles: &mut Vec<(Provider, PathBuf)>,
    home: &Path,
    driver: &str,
    config: Option<&JsonObject<'_>>,
    environment: Option<&JsonArray<'_>>,
) {
    let (provider, variable, filename) = match driver {
        "codex" => (Provider::Codex, "CODEX_HOME", "config.toml"),
        "claudeAgent" => (Provider::ClaudeCode, "CLAUDE_CONFIG_DIR", ".claude.json"),
        _ => return,
    };
    let explicit = config
        .and_then(|config| config.get_string("homePath"))
        .map(|path| path.trim())
        .filter(|path| !path.is_empty());
    let selected = explicit.or_else(|| {
        // The managed Codex runtime selects its shared home before setting CODEX_HOME
        // for its child, and disregards the instance's environment override.
        if provider == Provider::Codex
            && config
                .and_then(|c| c.get_string("setupMode"))
                .is_some_and(|mode| mode == "managed")
        {
            return None;
        }
        let env = environment?.iter().rev().find_map(|value| match value {
            JsonValue::Object(var)
                if var.get_string("name").is_some_and(|name| name == variable) =>
            {
                Some(var)
            }
            _ => None,
        })?;
        // Secret references are resolved inside T3. Never open its secret store.
        if env.get("secret").is_some() || env.get_boolean("sensitive") == Some(true) {
            return None;
        }
        env.get_string("value").map(|path| path.trim())
    });
    let Some(path) = selected else { return };
    let dir = if path == "~" {
        home.to_owned()
    } else if let Some(relative) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        home.join(relative.trim_start_matches('/'))
    } else if Path::new(path).is_absolute() {
        PathBuf::from(path)
    } else {
        // Relative provider homes depend on T3's working directory, not AutoLogin's.
        return;
    };
    let profile = (provider, dir.join(filename));
    if !profiles.contains(&profile) {
        profiles.push(profile);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn fresh_install_resolves_the_three_built_in_profiles_without_writing_files() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let profiles = read_profiles(home, &home.join(".t3/userdata/settings.json")).unwrap();
        assert_eq!(
            profiles,
            [
                (Provider::Codex, home.join(".codex/config.toml")),
                (Provider::Cursor, home.join(".cursor/mcp.json")),
                (Provider::ClaudeCode, home.join(".claude.json")),
            ]
        );
        assert_eq!(fs::read_dir(home).unwrap().count(), 0);
    }

    #[test]
    fn uses_t3_profile_precedence_for_managed_shadow_and_custom_instances() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let file = home.join("settings.json");
        fs::write(&file, r#"{
          "providers": {"codex":{"homePath":"~/stale"}, "claudeAgent":{"homePath":"~/legacy"}},
          "providerInstances": {
            "codex": {"driver":"codex","config":{"setupMode":"managed","homePath":"~/shared","shadowHomePath":"~/shadow"}},
            "other": {"driver":"codex","config":{"homePath":"~/shared"},"environment":[{"name":"CODEX_HOME","value":"~/ignored"}]},
            "work": {"driver":"claudeAgent","environment":[{"name":"CLAUDE_CONFIG_DIR","value":"~/work","sensitive":false}]},
            "ref": {"driver":"codex","environment":[{"name":"CODEX_HOME","value":"~/credential","sensitive":true}]},
            "relative": {"driver":"codex","config":{"homePath":"relative"}},
            "managed-env": {"driver":"codex","config":{"setupMode":"managed"},"environment":[{"name":"CODEX_HOME","value":"~/unused"}]},
            "unrelated": {"driver":"another","config":{"homePath":"~/other"}},
          }, // permitted by T3 Code
        }"#).unwrap();
        let profiles = read_profiles(home, &file).unwrap();
        assert_eq!(profiles.len(), 6);
        assert!(profiles.contains(&(Provider::Codex, home.join("shared/config.toml"))));
        assert!(profiles.contains(&(Provider::ClaudeCode, home.join("work/.claude.json"))));
        assert!(profiles.contains(&(Provider::ClaudeCode, home.join("legacy/.claude.json"))));
        assert_eq!(fs::read_dir(home).unwrap().count(), 1);
    }
}
