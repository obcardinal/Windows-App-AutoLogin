//! Locate supported local MCP clients without starting them or reading their account data.
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSBundle, NSString, NSURL};

#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Provider {
    Codex,
    Cursor,
    ClaudeCode,
    T3Code,
    Hermes,
}

impl Provider {
    pub(crate) const ALL: [Self; 5] = [
        Self::ClaudeCode,
        Self::Codex,
        Self::Cursor,
        Self::Hermes,
        Self::T3Code,
    ];

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Cursor => "cursor",
            Self::ClaudeCode => "claude-code",
            Self::T3Code => "t3-code",
            Self::Hermes => "hermes",
        }
    }

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Cursor => "Cursor",
            Self::ClaudeCode => "Claude Code",
            Self::T3Code => "T3 Code",
            Self::Hermes => "Hermes",
        }
    }

    pub(crate) fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|provider| provider.key() == key)
    }

    pub(crate) fn detected() -> Vec<Self> {
        let home = crate::user_paths::home_dir();
        let dirs = cli_directories(home.as_deref());
        Self::ALL
            .into_iter()
            .filter(|provider| {
                provider.has_cli(&dirs)
                    || provider.has_private_cli(home.as_deref())
                    || provider.has_app(home.as_deref())
            })
            .collect()
    }

    fn has_cli(self, directories: &[PathBuf]) -> bool {
        let names: &[&str] = match self {
            Self::Codex => &["codex"],
            Self::Cursor => &["cursor", "cursor-agent"],
            Self::ClaudeCode => &["claude"],
            Self::T3Code => &["t3"],
            Self::Hermes => &["hermes"],
        };
        directories.iter().any(|dir| {
            names.iter().any(|name| executable(&dir.join(name)))
                || self == Self::Cursor && {
                    // Cursor also installs a generic `agent` launcher. Identify its target so
                    // an unrelated executable named `agent` doesn't advertise Cursor.
                    let launcher = dir.join("agent");
                    executable(&launcher)
                        && fs::canonicalize(launcher).is_ok_and(|target| {
                            target
                                .components()
                                .any(|part| part.as_os_str() == "cursor-agent")
                        })
                }
        })
    }

    fn has_private_cli(self, home: Option<&Path>) -> bool {
        let (var, folder, executable_path) = match self {
            Self::T3Code => ("T3CODE_HOME", ".t3", "bin/t3"),
            Self::Hermes => ("HERMES_HOME", ".hermes", "hermes-agent/venv/bin/hermes"),
            _ => return false,
        };
        std::env::var_os(var)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .into_iter()
            .chain(home.map(|path| path.join(folder)))
            .any(|path| executable(&path.join(executable_path)))
    }

    fn has_app(self, home: Option<&Path>) -> bool {
        let (identifiers, names): (&[&str], &[&str]) = match self {
            Self::Codex => (&["com.openai.codex"], &["Codex.app", "ChatGPT.app"]),
            Self::Cursor => (&["com.todesktop.230313mzl4w4u92"], &["Cursor.app"]),
            Self::ClaudeCode => (&["com.anthropic.claudefordesktop"], &["Claude.app"]),
            Self::T3Code => (
                &["com.t3tools.t3code"],
                &["T3 Code.app", "T3 Code (Beta).app"],
            ),
            Self::Hermes => (
                &[
                    "com.nousresearch.hermes",
                    "com.nousresearch.hermes.setup",
                    "com.nousresearch.hermes-bundled",
                ],
                &["Hermes.app", "Hermes Agent.app"],
            ),
        };
        // A mounted installer can be the preferred copy even when a moved or
        // renamed installation is also registered.
        let workspace = NSWorkspace::sharedWorkspace();
        let registered = identifiers
            .iter()
            .flat_map(|id| {
                let id = NSString::from_str(id);
                if objc2::available!(macos = 12.0) {
                    workspace
                        .URLsForApplicationsWithBundleIdentifier(&id)
                        .to_vec()
                } else {
                    workspace
                        .URLForApplicationWithBundleIdentifier(&id)
                        .into_iter()
                        .collect()
                }
            })
            .filter_map(|url| url.to_file_path());
        let application_dirs = [
            Some(PathBuf::from("/Applications")),
            home.map(|h| h.join("Applications")),
        ];
        let standard = application_dirs
            .into_iter()
            .flatten()
            .flat_map(|dir| names.iter().map(move |name| dir.join(name)));
        registered.chain(standard).any(|path| {
            let Some(bundle) = path
                .to_str()
                .and_then(|path| NSBundle::bundleWithPath(&NSString::from_str(path)))
            else {
                return false;
            };
            if !bundle
                .executableURL()
                .and_then(|url| url.to_file_path())
                .is_some_and(|bin| executable(&bin))
            {
                return false;
            }
            if self == Self::Codex
                && executable(
                    &path.join("Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex"),
                )
            {
                return true;
            }
            if !bundle
                .bundleIdentifier()
                .is_some_and(|id| identifiers.contains(&id.to_string().as_str()))
            {
                return false;
            }
            if self == Self::ClaudeCode {
                let version = bundle
                    .objectForInfoDictionaryKey(&NSString::from_str("CFBundleShortVersionString"));
                let version = version.as_ref().and_then(|v| v.downcast_ref::<NSString>());
                // Anthropic documents the Code tab's pane layout in Desktop 1.2581.0.
                // Earlier chat-only desktop installations must not be mistaken for Code.
                return version.is_some_and(|v| claude_desktop_has_code(&v.to_string()))
                    || executable(&path.join("Contents/Helpers/claude-ssh-askpass"));
            }
            true
        })
    }
}

fn executable(path: &Path) -> bool {
    if !fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    {
        return false;
    }
    // Resolve launcher and directory symlinks before checking their location.
    let Ok(target) = fs::canonicalize(path) else {
        return false;
    };
    if target
        .components()
        .any(|part| matches!(part.as_os_str().to_str(), Some(".Trash" | ".Trashes")))
    {
        return false;
    }
    unsafe extern "C" {
        fn waal_mcp_on_installer_image(url: &NSURL) -> bool;
    }
    NSURL::from_file_path(target).is_some_and(|url| {
        // The native helper borrows this live URL only for the synchronous call.
        !unsafe { waal_mcp_on_installer_image(&url) }
    })
}

fn claude_desktop_has_code(version: &str) -> bool {
    let mut parts = version.split('.');
    let Some(major) = parts.next().and_then(|s| s.parse::<u32>().ok()) else {
        return false;
    };
    let Some(minor) = parts.next().and_then(|s| s.parse::<u32>().ok()) else {
        return false;
    };
    (major, minor) >= (1, 2581)
}

fn cli_directories(home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .iter()
        .flat_map(|paths| std::env::split_paths(paths))
        .filter(|p| p.is_absolute())
        .collect();
    for var in ["XDG_BIN_HOME", "NVM_BIN", "PNPM_HOME"] {
        dirs.extend(
            std::env::var_os(var)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute()),
        );
    }
    for var in [
        "HOMEBREW_PREFIX",
        "NPM_CONFIG_PREFIX",
        "VOLTA_HOME",
        "BUN_INSTALL",
    ] {
        dirs.extend(
            std::env::var_os(var)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join("bin")),
        );
    }
    dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    if let Some(home) = home {
        for relative in [
            ".local/bin",
            ".claude/local",
            ".npm-global/bin",
            ".volta/bin",
            ".bun/bin",
            "Library/pnpm",
        ] {
            dirs.push(home.join(relative));
        }
        // GUI apps don't inherit PATH set by the shell's nvm initialization.
        let nvm = std::env::var_os("NVM_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".nvm"));
        if let Ok(versions) = fs::read_dir(nvm.join("versions/node")) {
            dirs.extend(versions.flatten().map(|v| v.path().join("bin")));
        }
    }
    dirs.sort_unstable();
    dirs.dedup();
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn client_list_is_alphabetical_by_display_name() {
        assert!(Provider::ALL.map(Provider::title).is_sorted());
    }

    #[test]
    fn cli_discovery_requires_a_runnable_client_and_identifies_the_generic_cursor_launcher() {
        let root = tempfile::tempdir().unwrap();
        let dirs = [root.path().to_owned()];
        fs::create_dir(root.path().join(".cursor")).unwrap();
        let claude = root.path().join("claude");
        fs::write(&claude, b"").unwrap();
        fs::set_permissions(&claude, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(!Provider::ClaudeCode.has_cli(&dirs));
        fs::set_permissions(&claude, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(Provider::ClaudeCode.has_cli(&dirs));
        let agent = root.path().join("agent");
        symlink(&claude, &agent).unwrap();
        assert!(!Provider::Cursor.has_cli(&dirs));
        fs::remove_file(&agent).unwrap();
        let cursor = root.path().join("lib/cursor-agent/versions/current");
        fs::create_dir_all(&cursor).unwrap();
        fs::copy(&claude, cursor.join("agent")).unwrap();
        symlink(cursor.join("agent"), &agent).unwrap();
        assert!(Provider::Cursor.has_cli(&dirs));
        assert!(!Provider::Codex.has_cli(&dirs));
    }

    #[test]
    fn a_launcher_pointing_into_the_trash_is_not_an_installed_client() {
        let root = tempfile::tempdir().unwrap();
        let dirs = [root.path().join("bin")];
        fs::create_dir(&dirs[0]).unwrap();
        let trash = root.path().join(".Trash");
        fs::create_dir(&trash).unwrap();
        let target = trash.join("hermes");
        fs::write(&target, b"").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
        symlink(target, dirs[0].join("hermes")).unwrap();
        assert!(!Provider::Hermes.has_cli(&dirs));
    }

    #[test]
    #[ignore = "requires WAAL_TEST_INSTALLER_EXECUTABLE on a mounted read-only disk image"]
    fn a_runnable_copy_on_an_installer_image_does_not_count_as_installed() {
        let target = PathBuf::from(std::env::var_os("WAAL_TEST_INSTALLER_EXECUTABLE").unwrap());
        let metadata = fs::metadata(&target).unwrap();
        assert!(metadata.is_file() && metadata.permissions().mode() & 0o111 != 0);
        assert!(!executable(&target));

        let root = tempfile::tempdir().unwrap();
        symlink(target, root.path().join("t3")).unwrap();
        assert!(!Provider::T3Code.has_cli(&[root.path().to_owned()]));
    }

    #[test]
    fn known_code_capable_claude_desktop_versions_are_identified() {
        assert!(!claude_desktop_has_code("0.12.45"));
        assert!(!claude_desktop_has_code("invalid"));
        assert!(claude_desktop_has_code("1.2581.0"));
        assert!(claude_desktop_has_code("5.11492.5"));
    }
}
