//! T3 starts provider clients with their existing stdio registrations. Attribute these
//! sessions once at startup so the supervisor applies the T3 preference to every call.
use std::mem::{size_of, MaybeUninit};
use std::path::Path;

use objc2_foundation::{NSBundle, NSString};

use crate::macos_identity::process_executable_path;
use crate::macos_mcp_clients::Provider;

pub(super) fn effective_client(registered: Provider) -> Provider {
    resolve(registered, || {
        // Codex sets this on stdio servers per thread. Claude sets it on the session.
        // Cursor can omit it when creating its MCP subprocess.
        std::env::var("T3CODE_THREAD_ID").is_ok_and(|id| !id.trim().is_empty()) || has_t3_ancestor()
    })
}

fn resolve(registered: Provider, in_t3: impl FnOnce() -> bool) -> Provider {
    if matches!(
        registered,
        Provider::Codex | Provider::ClaudeCode | Provider::Cursor
    ) && in_t3()
    {
        Provider::T3Code
    } else {
        registered
    }
}

fn has_t3_ancestor() -> bool {
    let mut pid = unsafe { libc::getppid() };
    for _ in 0..32 {
        if pid <= 1 {
            break;
        }
        if let Ok(Some(executable)) = process_executable_path(pid) {
            if is_t3_executable(&executable) {
                return true;
            }
        }
        let Some(parent) = parent_pid(pid) else { break };
        pid = parent;
    }
    false
}

fn parent_pid(pid: i32) -> Option<i32> {
    let mut info = MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = size_of::<libc::proc_bsdinfo>() as i32;
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if written != size {
        return None;
    }
    // proc_pidinfo filled the complete struct. No command line or environment is read.
    let info = unsafe { info.assume_init() };
    i32::try_from(info.pbi_ppid)
        .ok()
        .filter(|parent| *parent != pid)
}

fn is_t3_executable(path: &Path) -> bool {
    if path.file_name().is_some_and(|name| name == "t3") {
        // The official installer and npm launcher both start runtime/versions/<version>/t3.
        if let Some(version) = path.parent() {
            if version
                .parent()
                .is_some_and(|dir| dir.ends_with("runtime/versions"))
                && version.join(".install-complete").is_file()
            {
                return true;
            }
        }
    }
    path.ancestors()
        .filter(|dir| dir.extension().is_some_and(|ext| ext == "app"))
        .filter_map(Path::to_str)
        .filter_map(|dir| NSBundle::bundleWithPath(&NSString::from_str(dir)))
        .any(|bundle| {
            bundle
                .bundleIdentifier()
                .is_some_and(|id| id.to_string() == "com.t3tools.t3code")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_inherited_provider_registrations_use_the_t3_preference() {
        for provider in [Provider::Codex, Provider::ClaudeCode, Provider::Cursor] {
            assert_eq!(resolve(provider, || true), Provider::T3Code);
            assert_eq!(resolve(provider, || false), provider);
        }
        for provider in [Provider::Hermes, Provider::T3Code] {
            assert_eq!(
                resolve(provider, || panic!("unexpected host lookup")),
                provider
            );
        }
    }

    #[test]
    fn cli_identification_requires_a_completed_t3_runtime_install() {
        let root = tempfile::tempdir().unwrap();
        let version = root.path().join("runtime/versions/0.1.13");
        std::fs::create_dir_all(&version).unwrap();
        let t3 = version.join("t3");
        assert!(!is_t3_executable(&t3));
        std::fs::write(version.join(".install-complete"), b"0.1.13\n").unwrap();
        assert!(is_t3_executable(&t3));
        assert!(!is_t3_executable(&version.join("codex")));
        assert!(!is_t3_executable(&root.path().join("bin/t3")));
    }

    #[test]
    fn desktop_identification_uses_the_bundle_identifier_even_after_a_rename() {
        let root = tempfile::tempdir().unwrap();
        for (name, id, expected) in [
            ("Renamed", "com.t3tools.t3code", true),
            ("T3 Code (Beta)", "com.example.unrelated", false),
        ] {
            let contents = root.path().join(format!("{name}.app/Contents"));
            let executable = contents.join("MacOS/backend");
            std::fs::create_dir_all(executable.parent().unwrap()).unwrap();
            std::fs::write(&executable, b"").unwrap();
            std::fs::write(
                contents.join("Info.plist"),
                format!("<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{id}</string><key>CFBundleExecutable</key><string>backend</string><key>CFBundlePackageType</key><string>APPL</string></dict></plist>"),
            ).unwrap();
            assert_eq!(is_t3_executable(&executable), expected);
        }
    }
}
