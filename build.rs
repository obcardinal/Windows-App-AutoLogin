use std::{
    env,
    error::Error,
    fs,
    path::{Path, PathBuf},
};

const DEVELOPMENT_MACOS_BUNDLE_ID: &str = "obcardinal.windows-app-autologin";
const PRODUCTION_APP_NAME: &str = "WindowsAppAutoLogin";
const PRODUCTION_WINDOWS_BINARY: &str = "windows-app-autologin";
const FULL_UI_WINDOWS_BINARY: &str = "windows-app-autologin-ui";
const DIAGNOSTICS_APP_NAME: &str = "WindowsAppAutoLoginDiagnostics";
const WINDOWS_UIACCESS_MANIFEST_ENV: &str = "WAAL_WINDOWS_UIACCESS_MANIFEST";
const RELEASE_GIT_COMMIT_ENV: &str = "WAAL_RELEASE_GIT_COMMIT";
const RELEASE_GIT_TREE_ENV: &str = "WAAL_RELEASE_GIT_TREE";
const RELEASE_CARGO_VERSION_ENV: &str = "WAAL_RELEASE_CARGO_VERSION";
const RELEASE_RUSTC_VERSION_ENV: &str = "WAAL_RELEASE_RUSTC_VERSION";
const RELEASE_CARGO_SHA256_ENV: &str = "WAAL_RELEASE_CARGO_SHA256";
const RELEASE_RUSTC_SHA256_ENV: &str = "WAAL_RELEASE_RUSTC_SHA256";
const RELEASE_RUST_SYSROOT_SHA256_ENV: &str = "WAAL_RELEASE_RUST_SYSROOT_SHA256";
const RELEASE_NATIVE_TOOLCHAIN_SHA256_ENV: &str = "WAAL_RELEASE_NATIVE_TOOLCHAIN_SHA256";
const RELEASE_MATERIALS_SHA256_ENV: &str = "WAAL_RELEASE_MATERIALS_SHA256";
const WINDOWS_AUTHENTICODE_PUBLISHER_ENV: &str = "WAAL_WINDOWS_AUTHENTICODE_PUBLISHER";
const WINDOWS_AUTHENTICODE_CERT_SHA256_ENV: &str = "WAAL_WINDOWS_AUTHENTICODE_CERT_SHA256";
const MACOS_RELEASE_WORKFLOW: &str =
    "obcardinal/Windows-App-AutoLogin/.github/workflows/macos-release.yml@refs/heads/main";
const HOSTED_BUILD_ENV: &[(&str, &str)] = &[
    ("GITHUB_ACTIONS", "true"),
    ("GITHUB_EVENT_NAME", "workflow_dispatch"),
    ("GITHUB_WORKFLOW_REF", MACOS_RELEASE_WORKFLOW),
    ("RUNNER_ENVIRONMENT", "github-hosted"),
    ("RUNNER_OS", "macOS"),
    ("RUNNER_ARCH", "ARM64"),
    ("CARGO_CFG_TARGET_ARCH", "aarch64"),
    (
        "WAAL_RELEASE_BUNDLE_ID",
        "com.obcardinal.WindowsAppAutoLogin",
    ),
    ("WAAL_MACOS_TEAM_ID", "76C2QW8JV3"),
];

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        build_swift_ui();
        let bridge = "src/macos_lock_screen_capture.m";
        println!("cargo:rerun-if-changed={bridge}");
        println!("cargo:rerun-if-changed=src/macos_lock_controls.h");
        println!("cargo:rerun-if-changed=src/macos_lock_controls.m");
        println!("cargo:rerun-if-changed=src/macos_masked_field.h");
        println!("cargo:rerun-if-changed=src/macos_masked_field.m");
        println!("cargo:rerun-if-changed=src/macos_guest_viewport.h");
        println!("cargo:rerun-if-changed=src/macos_guest_viewport.m");
        println!("cargo:rerun-if-changed=src/macos_model_cache_watch.m");
        println!("cargo:rerun-if-changed=src/macos_vm_mouse.h");
        println!("cargo:rerun-if-changed=src/macos_vm_mouse.m");
        println!("cargo:rerun-if-changed=src/macos_mcp_volume.m");
        let mut native = cc::Build::new();
        native
            .file(bridge)
            .file("src/macos_lock_controls.m")
            .file("src/macos_masked_field.m")
            .file("src/macos_guest_viewport.m")
            .file("src/macos_model_cache_watch.m")
            .file("src/macos_vm_mouse.m")
            .file("src/macos_mcp_volume.m")
            .file("macos/NativeUI/Password.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .compile("waal_lock_screen_capture");
        // Rust's final link omits Clang's default libraries. The bridge's
        // @available checks need compiler-rt on older deployment targets.
        let output = native
            .get_compiler()
            .to_command()
            .arg("-print-file-name=libclang_rt.osx.a")
            .output()
            .expect("locate the macOS Clang runtime");
        let runtime = std::str::from_utf8(&output.stdout)
            .expect("Clang runtime path")
            .trim();
        assert!(
            output.status.success() && Path::new(runtime).is_file(),
            "Clang macOS runtime not found"
        );
        println!("cargo:rustc-link-arg={runtime}");
        println!("cargo:rustc-link-arg=-Wl,-weak_framework,ScreenCaptureKit");
        println!("cargo:rustc-link-lib=framework=Vision");
        println!("cargo:rustc-link-lib=framework=CoreServices");
        println!("cargo:rustc-link-lib=framework=DiskArbitration");
    }
    let icon = Path::new("assets/icon.png");
    let tray_icon = Path::new("assets/icon_tray.png");
    let inter_font = Path::new("assets/fonts/InterVariable.ttf");

    println!("cargo:rerun-if-changed={}", icon.display());
    println!("cargo:rerun-if-changed={}", tray_icon.display());
    println!("cargo:rerun-if-changed={}", inter_font.display());
    println!("cargo:rerun-if-env-changed=WAAL_RELEASE_BUNDLE_ID");
    println!("cargo:rerun-if-env-changed=WAAL_DIAGNOSTICS_BUNDLE_ID");
    println!("cargo:rerun-if-env-changed=WAAL_MACOS_TEAM_ID");
    println!("cargo:rerun-if-env-changed=WAAL_DEVELOPMENT_RELEASE");
    println!("cargo:rerun-if-env-changed=WAAL_EMBED_DEVELOPMENT_MACOS_BUNDLE_PATH");
    println!("cargo:rerun-if-env-changed=WAAL_DEVELOPMENT_MACOS_BUNDLE_PATH");
    println!("cargo:rerun-if-env-changed={RELEASE_GIT_COMMIT_ENV}");
    println!("cargo:rerun-if-env-changed={RELEASE_GIT_TREE_ENV}");
    println!("cargo:rerun-if-env-changed={RELEASE_CARGO_VERSION_ENV}");
    println!("cargo:rerun-if-env-changed={RELEASE_RUSTC_VERSION_ENV}");
    println!("cargo:rerun-if-env-changed={RELEASE_CARGO_SHA256_ENV}");
    println!("cargo:rerun-if-env-changed={RELEASE_RUSTC_SHA256_ENV}");
    println!("cargo:rerun-if-env-changed={RELEASE_RUST_SYSROOT_SHA256_ENV}");
    println!("cargo:rerun-if-env-changed={RELEASE_NATIVE_TOOLCHAIN_SHA256_ENV}");
    println!("cargo:rerun-if-env-changed={RELEASE_MATERIALS_SHA256_ENV}");
    println!("cargo:rerun-if-env-changed=WAAL_PUBLISHABLE_RELEASE");
    println!("cargo:rerun-if-env-changed=WAAL_GITHUB_RELEASE_BUILD");
    println!("cargo:rerun-if-env-changed=GITHUB_WORKFLOW_SHA");
    for (name, _) in HOSTED_BUILD_ENV {
        println!("cargo:rerun-if-env-changed={name}");
    }
    println!("cargo:rerun-if-env-changed=WAAL_LOCAL_SIGNED_RELEASE");
    println!("cargo:rerun-if-env-changed={WINDOWS_UIACCESS_MANIFEST_ENV}");
    println!("cargo:rerun-if-env-changed={WINDOWS_AUTHENTICODE_PUBLISHER_ENV}");
    println!("cargo:rerun-if-env-changed={WINDOWS_AUTHENTICODE_CERT_SHA256_ENV}");
    println!("cargo:rustc-check-cfg=cfg(waal_release_profile)");
    println!("cargo:rustc-check-cfg=cfg(waal_publishable_release)");
    if env::var("PROFILE").as_deref() == Ok("release") {
        println!("cargo:rustc-cfg=waal_release_profile");
    }
    if publishable_release_requested() {
        println!("cargo:rustc-cfg=waal_publishable_release");
    }
    embed_windows_resources(icon).expect("embed Windows resources");

    let macos_identity = macos_identity();
    let macos_bundle_id = macos_identity.bundle_id.clone();
    let macos_team_id = macos_team_id();
    let release_provenance = release_provenance();
    let windows_authenticode_publisher = windows_authenticode_publisher();
    let windows_authenticode_cert_sha256 = windows_authenticode_cert_sha256();
    // APP_NAME is a persistent storage and login-item identifier. Only the macOS
    // bundle filename follows the user-facing product name.
    println!("cargo:rerun-if-changed=macos/BundleName.txt");
    let (app_name, bundle_name) = if env::var_os("CARGO_FEATURE_RELEASE_DIAGNOSTICS").is_some() {
        (DIAGNOSTICS_APP_NAME, DIAGNOSTICS_APP_NAME)
    } else {
        (
            PRODUCTION_APP_NAME,
            include_str!("macos/BundleName.txt").trim(),
        )
    };
    let app_name = if env::var_os("CARGO_FEATURE_NATIVE_UI_PREVIEW").is_some() {
        assert!(
            env::var("PROFILE").as_deref() != Ok("release"),
            "The isolated UI preview is a local debug build"
        );
        "WindowsAppAutoLoginPreview"
    } else {
        app_name
    };
    let trusted_bundle_path = format!("/Applications/{bundle_name}.app");
    let development_bundle_path =
        development_bundle_path(&macos_identity, &macos_team_id, bundle_name);
    println!("cargo:rustc-env=WAAL_APP_NAME={app_name}");
    println!("cargo:rustc-env=WAAL_TRUSTED_MACOS_BUNDLE_PATH={trusted_bundle_path}");
    println!("cargo:rustc-env=WAAL_DEVELOPMENT_MACOS_BUNDLE_PATH={development_bundle_path}");
    println!("cargo:rustc-env=WAAL_TRUSTED_APP_BUNDLE_ID={macos_bundle_id}");
    println!("cargo:rustc-env=WAAL_TRUSTED_APP_TEAM_ID={macos_team_id}");
    println!(
        "cargo:rustc-env={WINDOWS_AUTHENTICODE_PUBLISHER_ENV}={windows_authenticode_publisher}"
    );
    println!(
        "cargo:rustc-env={WINDOWS_AUTHENTICODE_CERT_SHA256_ENV}={windows_authenticode_cert_sha256}"
    );

    let fingerprint = [icon, tray_icon]
        .into_iter()
        .map(asset_fingerprint)
        .collect::<Vec<_>>()
        .join(":");

    println!("cargo:rustc-env=WAAL_ICON_ASSET_FINGERPRINT={fingerprint}");
    write_build_metadata(
        &macos_identity,
        &macos_team_id,
        &windows_authenticode_publisher,
        &windows_authenticode_cert_sha256,
        &release_provenance,
    );
}

fn build_swift_ui() {
    use std::process::Command;
    let root = Path::new("macos/NativeUI");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let obj = out.join("AutoLoginUI.o");
    let target = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64-apple-macos11.0",
        Ok("x86_64") => "x86_64-apple-macos11.0",
        _ => panic!("unsupported macOS architecture"),
    };
    println!("cargo:rerun-if-changed={}", root.display());
    let mut cmd = Command::new("/usr/bin/xcrun");
    cmd.args([
        "--sdk",
        "macosx",
        "swiftc",
        "-O",
        "-whole-module-optimization",
        "-parse-as-library",
        "-module-name",
        "AutoLoginUI",
        "-emit-object",
        "-target",
        target,
        "-import-objc-header",
    ])
    .arg(root.join("NativeCore.h"));
    if env::var_os("CARGO_FEATURE_DIAGNOSTICS_UI").is_some() {
        cmd.args(["-D", "WAAL_DIAGNOSTICS"]);
    }
    for source in [
        "Accounts.swift",
        "Diagnostics.swift",
        "NativeControls.swift",
        "NativeHelp.swift",
        "NativeChoicePopup.swift",
        "NativeTheme.swift",
        "NativeLabelSelection.swift",
        "Settings.swift",
        "PhoneWizard.swift",
        "NativeCore.swift",
        "Panel.swift",
    ] {
        cmd.arg(root.join(source));
    }
    assert!(
        cmd.arg("-o")
            .arg(&obj)
            .status()
            .expect("compile Swift interface")
            .success(),
        "could not compile the AppKit interface"
    );
    // Keep the interface in the signed Rust executable. Rust-only tools and unit tests
    // pull the object from the archive only when they reference the native UI.
    let archive = out.join("libwaal_native_ui.a");
    assert!(Command::new("/usr/bin/xcrun")
        .args(["libtool", "-static", "-o"])
        .arg(&archive)
        .arg(&obj)
        .status()
        .expect("archive Swift object")
        .success());
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=waal_native_ui");
    let swift = Command::new("/usr/bin/xcrun")
        .args(["--find", "swiftc"])
        .output()
        .expect("find Swift runtime");
    assert!(swift.status.success());
    let tool = PathBuf::from(std::str::from_utf8(&swift.stdout).unwrap().trim());
    let runtime = tool.parent().unwrap().join("../lib/swift/macosx");
    println!("cargo:rustc-link-search=native={}", runtime.display());
    println!("cargo:rustc-link-search=native=/usr/lib/swift");
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
}

fn embed_windows_resources(icon: &Path) -> Result<(), Box<dyn Error>> {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return Ok(());
    }

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").ok_or("OUT_DIR is set")?);
    let ico_path = out_dir.join("WindowsAppAutoLogin.ico");
    let manifest_path = out_dir.join("WindowsAppAutoLogin.manifest");
    let icon_rc_path = out_dir.join("WindowsAppAutoLoginIcon.rc");
    let uiaccess_rc_path = out_dir.join("WindowsAppAutoLoginUIAccess.rc");
    let include_uiaccess_manifest = windows_uiaccess_manifest_requested();
    write_windows_icon(icon, &ico_path)?;

    let icon_rc = format!("1 ICON \"{}\"\n", rc_escaped_path(&ico_path));
    fs::write(&icon_rc_path, icon_rc)?;
    embed_resource::compile_for(
        &icon_rc_path,
        [PRODUCTION_WINDOWS_BINARY, FULL_UI_WINDOWS_BINARY],
        embed_resource::NONE,
    )
    .manifest_optional()
    .map_err(|err| format!("failed to compile Windows icon resource: {err}"))?;

    if include_uiaccess_manifest {
        fs::write(&manifest_path, windows_application_manifest())?;
        let uiaccess_rc = format!("1 24 \"{}\"\n", rc_escaped_path(&manifest_path));
        fs::write(&uiaccess_rc_path, uiaccess_rc)?;
        // The full-UI helper must run without UIAccess. Only the signed,
        // trusted-location production supervisor receives this manifest.
        embed_resource::compile_for(
            &uiaccess_rc_path,
            [PRODUCTION_WINDOWS_BINARY],
            embed_resource::NONE,
        )
        .manifest_required()
        .map_err(|err| format!("failed to compile Windows UIAccess manifest: {err}"))?;
    }
    Ok(())
}

fn windows_uiaccess_manifest_requested() -> bool {
    if !truthy_env(WINDOWS_UIACCESS_MANIFEST_ENV) {
        return false;
    }
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || env::var("PROFILE").as_deref() != Ok("release")
    {
        panic!(
            "{WINDOWS_UIACCESS_MANIFEST_ENV}=1 is accepted only for Windows release-profile builds that will be signed and installed in a trusted location"
        );
    }
    true
}

fn windows_application_manifest() -> &'static str {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="1.0.0.0" processorArchitecture="*" name="obcardinal.WindowsAppAutoLogin" type="win32"/>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="true"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
</assembly>
"#
}

fn write_windows_icon(png_path: &Path, ico_path: &Path) -> Result<(), Box<dyn Error>> {
    let icon = image::open(png_path)?;
    let sizes = [16, 24, 32, 48, 64, 128, 256];
    let mut frames = Vec::with_capacity(sizes.len());
    for size in sizes {
        let rgba = icon
            .resize_exact(size, size, image::imageops::FilterType::Lanczos3)
            .to_rgba8();
        frames.push(image::codecs::ico::IcoFrame::as_png(
            rgba.as_raw(),
            size,
            size,
            image::ColorType::Rgba8.into(),
        )?);
    }
    let ico = fs::File::create(ico_path)?;
    image::codecs::ico::IcoEncoder::new(ico).encode_images(&frames)?;
    if fs::metadata(ico_path)?.len() == 0 {
        return Err(format!("generated Windows icon is empty: {}", ico_path.display()).into());
    }
    Ok(())
}

fn rc_escaped_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "\\\\")
}

struct MacosIdentity {
    bundle_id: String,
    production_bundle_id: String,
    non_production_identity: bool,
}

struct ReleaseProvenance {
    git_commit: String,
    git_tree: String,
    cargo_version: String,
    rustc_version: String,
    cargo_sha256: String,
    rustc_sha256: String,
    rust_sysroot_sha256: String,
    native_toolchain_sha256: String,
    materials_sha256: String,
}

fn build_metadata(
    macos_identity: &MacosIdentity,
    macos_team_id: &str,
    windows_authenticode_publisher: &str,
    windows_authenticode_cert_sha256: &str,
    release_provenance: &ReleaseProvenance,
    debug_assertions: bool,
) -> String {
    let publishable_release = publishable_release_requested();
    let local_signed_release = local_signed_release_requested();
    let artifact_kind = if publishable_release {
        "release"
    } else if env::var_os("CARGO_FEATURE_RELEASE_DIAGNOSTICS").is_some() {
        "release-diagnostics"
    } else if local_signed_release && !macos_identity.non_production_identity {
        "local-signed-release"
    } else {
        "development"
    };
    let (attestation, producer_attribution) = if publishable_release {
        ("github-artifact-attestation", "github-hosted-actions")
    } else {
        (
            "none-local-shared-security-context",
            "unavailable-local-shared-security-context",
        )
    };
    format!(
        "WAAL_BUILD_METADATA_V1;artifact-kind={};publishable={};attestation={};producer-attribution={};profile={};target-os={};target-arch={};debug-assertions={};debug-fill={};dev-tools={};diagnostics-ui={};release-diagnostics={};macos-bundle-id={};production-macos-bundle-id={};non-production-macos-identity={};macos-team-id={};windows-authenticode-publisher={};windows-authenticode-cert-sha256={};source-git-commit={};source-git-tree={};release-cargo-version={};release-rustc-version={};release-cargo-sha256={};release-rustc-sha256={};release-rust-sysroot-sha256={};release-native-toolchain-sha256={};release-materials-sha256={};",
        artifact_kind,
        publishable_release,
        attestation,
        producer_attribution,
        env::var("PROFILE").unwrap_or_else(|_| "unknown".to_string()),
        metadata_component_env("CARGO_CFG_TARGET_OS"),
        metadata_component_env("CARGO_CFG_TARGET_ARCH"),
        debug_assertions,
        env::var_os("CARGO_FEATURE_DEBUG_FILL").is_some(),
        env::var_os("CARGO_FEATURE_DEV_TOOLS").is_some(),
        env::var_os("CARGO_FEATURE_DIAGNOSTICS_UI").is_some(),
        env::var_os("CARGO_FEATURE_RELEASE_DIAGNOSTICS").is_some(),
        macos_identity.bundle_id.as_str(),
        macos_identity.production_bundle_id.as_str(),
        macos_identity.non_production_identity,
        macos_team_id,
        windows_authenticode_publisher,
        windows_authenticode_cert_sha256,
        release_provenance.git_commit,
        release_provenance.git_tree,
        release_provenance.cargo_version,
        release_provenance.rustc_version,
        release_provenance.cargo_sha256,
        release_provenance.rustc_sha256,
        release_provenance.rust_sysroot_sha256,
        release_provenance.native_toolchain_sha256,
        release_provenance.materials_sha256,
    )
}

fn write_build_metadata(
    macos_identity: &MacosIdentity,
    macos_team_id: &str,
    windows_authenticode_publisher: &str,
    windows_authenticode_cert_sha256: &str,
    release_provenance: &ReleaseProvenance,
) {
    // Keep the marker separated from neighboring printable constants after LTO so
    // release packaging can reliably extract it with `strings`.
    let debug_metadata = format!(
        "\0{}\0",
        build_metadata(
            macos_identity,
            macos_team_id,
            windows_authenticode_publisher,
            windows_authenticode_cert_sha256,
            release_provenance,
            true,
        )
    );
    let release_metadata = format!(
        "\0{}\0",
        build_metadata(
            macos_identity,
            macos_team_id,
            windows_authenticode_publisher,
            windows_authenticode_cert_sha256,
            release_provenance,
            false,
        )
    );
    let debug_bytes = rust_byte_array(&debug_metadata);
    let release_bytes = rust_byte_array(&release_metadata);
    let source = format!(
        r#"#[cfg(any(target_os = "macos", target_os = "windows"))]
#[used]
#[cfg(debug_assertions)]
#[cfg_attr(target_os = "macos", unsafe(link_section = "__TEXT,__const"))]
static WAAL_BUILD_METADATA_DEBUG: [u8; {}] = [{}];

#[cfg(any(target_os = "macos", target_os = "windows"))]
#[used]
#[cfg(not(debug_assertions))]
#[cfg_attr(target_os = "macos", unsafe(link_section = "__TEXT,__const"))]
static WAAL_BUILD_METADATA_RELEASE: [u8; {}] = [{}];
"#,
        debug_metadata.len(),
        debug_bytes,
        release_metadata.len(),
        release_bytes
    );

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR is set by Cargo"));
    fs::write(out_dir.join("waal_build_metadata.rs"), source)
        .expect("write WAAL build metadata source");
}

fn rust_byte_array(value: &str) -> String {
    value
        .as_bytes()
        .iter()
        .map(u8::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

fn release_provenance() -> ReleaseProvenance {
    let git_commit = trimmed_env(RELEASE_GIT_COMMIT_ENV);
    let git_tree = trimmed_env(RELEASE_GIT_TREE_ENV);
    let cargo_version = trimmed_env(RELEASE_CARGO_VERSION_ENV);
    let rustc_version = trimmed_env(RELEASE_RUSTC_VERSION_ENV);
    let cargo_sha256 = trimmed_env(RELEASE_CARGO_SHA256_ENV);
    let rustc_sha256 = trimmed_env(RELEASE_RUSTC_SHA256_ENV);
    let rust_sysroot_sha256 = trimmed_env(RELEASE_RUST_SYSROOT_SHA256_ENV);
    let native_toolchain_sha256 = trimmed_env(RELEASE_NATIVE_TOOLCHAIN_SHA256_ENV);
    let materials_sha256 = trimmed_env(RELEASE_MATERIALS_SHA256_ENV);
    let publishable_release = publishable_release_requested();
    let local_signed_release = local_signed_release_requested();
    let release_diagnostics = env::var_os("CARGO_FEATURE_RELEASE_DIAGNOSTICS").is_some();
    if publishable_release && (development_release_allowed() || local_signed_release) {
        panic!("WAAL_PUBLISHABLE_RELEASE is mutually exclusive with local development or signed-release modes");
    }
    if local_signed_release && development_release_allowed() {
        panic!("WAAL_LOCAL_SIGNED_RELEASE and WAAL_DEVELOPMENT_RELEASE are mutually exclusive");
    }
    if local_signed_release && (!is_macos_release_profile() || release_diagnostics) {
        panic!(
            "WAAL_LOCAL_SIGNED_RELEASE is accepted only for production-identity macOS release-profile builds"
        );
    }
    if is_macos_release_profile()
        && !development_release_allowed()
        && !publishable_release
        && !local_signed_release
    {
        panic!(
            "production-identity macOS release-profile builds must explicitly select an authenticated publishable builder or WAAL_LOCAL_SIGNED_RELEASE"
        );
    }
    let provenance_required =
        (is_macos_release_profile() && !development_release_allowed()) || publishable_release;

    if provenance_required
        && [
            git_commit.as_ref(),
            git_tree.as_ref(),
            cargo_version.as_ref(),
            rustc_version.as_ref(),
            cargo_sha256.as_ref(),
            rustc_sha256.as_ref(),
            rust_sysroot_sha256.as_ref(),
            native_toolchain_sha256.as_ref(),
            materials_sha256.as_ref(),
        ]
        .into_iter()
        .any(|value| value.is_none())
    {
        panic!(
            "release build observations must include Git commit/tree and Cargo/rustc version/hash fields"
        );
    }
    let supplied_count = [
        git_commit.is_some(),
        git_tree.is_some(),
        cargo_version.is_some(),
        rustc_version.is_some(),
        cargo_sha256.is_some(),
        rustc_sha256.is_some(),
        rust_sysroot_sha256.is_some(),
        native_toolchain_sha256.is_some(),
        materials_sha256.is_some(),
    ]
    .into_iter()
    .filter(|supplied| *supplied)
    .count();
    if supplied_count != 0 && supplied_count != 9 {
        panic!("release provenance fields must either all be set or all be absent");
    }

    let git_commit = git_commit.unwrap_or_default();
    let git_tree = git_tree.unwrap_or_default();
    let cargo_version = cargo_version.unwrap_or_default();
    let rustc_version = rustc_version.unwrap_or_default();
    let cargo_sha256 = cargo_sha256.unwrap_or_default();
    let rustc_sha256 = rustc_sha256.unwrap_or_default();
    let rust_sysroot_sha256 = rust_sysroot_sha256.unwrap_or_default();
    let native_toolchain_sha256 = native_toolchain_sha256.unwrap_or_default();
    let materials_sha256 = materials_sha256.unwrap_or_default();
    if !git_commit.is_empty() && !valid_git_sha1(&git_commit) {
        panic!("{RELEASE_GIT_COMMIT_ENV} must be an exact lowercase 40-hex Git object ID");
    }
    if !git_tree.is_empty() && !valid_git_sha1(&git_tree) {
        panic!("{RELEASE_GIT_TREE_ENV} must be an exact lowercase 40-hex Git object ID");
    }
    if !cargo_version.is_empty() && !valid_toolchain_version(&cargo_version) {
        panic!("{RELEASE_CARGO_VERSION_ENV} must be a numeric Rust toolchain version");
    }
    if !rustc_version.is_empty() && !valid_toolchain_version(&rustc_version) {
        panic!("{RELEASE_RUSTC_VERSION_ENV} must be a numeric Rust toolchain version");
    }
    if !cargo_version.is_empty() && cargo_version != rustc_version {
        panic!("release Cargo and rustc versions must match exactly");
    }
    if !cargo_sha256.is_empty() && !valid_sha256(&cargo_sha256) {
        panic!("{RELEASE_CARGO_SHA256_ENV} must be an exact lowercase SHA-256 digest");
    }
    if !rustc_sha256.is_empty() && !valid_sha256(&rustc_sha256) {
        panic!("{RELEASE_RUSTC_SHA256_ENV} must be an exact lowercase SHA-256 digest");
    }
    if !rust_sysroot_sha256.is_empty() && !valid_sha256(&rust_sysroot_sha256) {
        panic!("{RELEASE_RUST_SYSROOT_SHA256_ENV} must be an exact lowercase SHA-256 digest");
    }
    if !native_toolchain_sha256.is_empty() && !valid_sha256(&native_toolchain_sha256) {
        panic!("{RELEASE_NATIVE_TOOLCHAIN_SHA256_ENV} must be an exact lowercase SHA-256 digest");
    }
    if !materials_sha256.is_empty() && !valid_sha256(&materials_sha256) {
        panic!("{RELEASE_MATERIALS_SHA256_ENV} must be an exact lowercase SHA-256 digest");
    }

    ReleaseProvenance {
        git_commit,
        git_tree,
        cargo_version,
        rustc_version,
        cargo_sha256,
        rustc_sha256,
        rust_sysroot_sha256,
        native_toolchain_sha256,
        materials_sha256,
    }
}

fn publishable_release_requested() -> bool {
    if truthy_env("WAAL_PUBLISHABLE_RELEASE") {
        panic!(
            "WAAL_PUBLISHABLE_RELEASE is disabled: source-controlled build metadata cannot authenticate its own producer; publishability requires detached verification from an isolated authenticated builder"
        );
    }
    if !truthy_env("WAAL_GITHUB_RELEASE_BUILD") {
        return false;
    }
    // These checks identify the intended build mode. The release signer must
    // independently authenticate the executable digest and workflow commit.
    let commit = trimmed_env(RELEASE_GIT_COMMIT_ENV);
    if !is_macos_release_profile()
        || commit.as_ref().is_none_or(|value| !valid_git_sha1(value))
        || commit != trimmed_env("GITHUB_WORKFLOW_SHA")
        || HOSTED_BUILD_ENV
            .iter()
            .any(|(name, value)| env::var(name).as_deref() != Ok(*value))
        || env::vars_os().any(|(name, _)| {
            name.to_string_lossy().starts_with("CARGO_FEATURE_") && name != "CARGO_FEATURE_DEFAULT"
        })
    {
        panic!("WAAL_GITHUB_RELEASE_BUILD requires the main macOS release workflow, an Apple silicon runner, and the production configuration");
    }
    true
}

fn local_signed_release_requested() -> bool {
    truthy_env("WAAL_LOCAL_SIGNED_RELEASE")
}

fn windows_authenticode_publisher() -> String {
    let configured = trimmed_env(WINDOWS_AUTHENTICODE_PUBLISHER_ENV);
    let windows_target = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let required = windows_target && publishable_release_requested();

    if required && configured.is_none() {
        panic!(
            "{WINDOWS_AUTHENTICODE_PUBLISHER_ENV} must identify the Authenticode certificate subject for a publishable Windows release"
        );
    }
    if configured.is_some() && !required {
        panic!(
            "{WINDOWS_AUTHENTICODE_PUBLISHER_ENV} is accepted only for publishable Windows releases"
        );
    }

    let publisher = configured.unwrap_or_default();
    if publisher.len() > 512
        || publisher
            .chars()
            .any(|ch| matches!(ch, '\0' | '\r' | '\n' | ';'))
    {
        panic!(
            "{WINDOWS_AUTHENTICODE_PUBLISHER_ENV} contains characters that are unsafe in build metadata"
        );
    }
    publisher
}

fn windows_authenticode_cert_sha256() -> String {
    let configured = trimmed_env(WINDOWS_AUTHENTICODE_CERT_SHA256_ENV);
    let windows_target = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let required = windows_target && publishable_release_requested();

    if required && configured.is_none() {
        panic!(
            "{WINDOWS_AUTHENTICODE_CERT_SHA256_ENV} must pin the signer certificate for a publishable Windows release"
        );
    }
    if configured.is_some() && !required {
        panic!(
            "{WINDOWS_AUTHENTICODE_CERT_SHA256_ENV} is accepted only for publishable Windows releases"
        );
    }

    let fingerprint = configured.unwrap_or_default();
    if !fingerprint.is_empty() && !valid_sha256(&fingerprint) {
        panic!(
            "{WINDOWS_AUTHENTICODE_CERT_SHA256_ENV} must be an exact lowercase SHA-256 certificate fingerprint"
        );
    }
    fingerprint
}

fn macos_identity() -> MacosIdentity {
    let release_diagnostics = env::var_os("CARGO_FEATURE_RELEASE_DIAGNOSTICS").is_some();
    let release_profile = is_macos_release_profile();
    let development_release = development_release_allowed();
    if release_diagnostics {
        let Some(bundle_id) = trimmed_env("WAAL_DIAGNOSTICS_BUNDLE_ID") else {
            if release_profile {
                panic!("WAAL_DIAGNOSTICS_BUNDLE_ID must be set for release diagnostics builds");
            }
            return MacosIdentity {
                bundle_id: DEVELOPMENT_MACOS_BUNDLE_ID.to_string(),
                production_bundle_id: trimmed_env("WAAL_RELEASE_BUNDLE_ID").unwrap_or_default(),
                non_production_identity: true,
            };
        };
        validate_non_development_bundle_id(&bundle_id, "WAAL_DIAGNOSTICS_BUNDLE_ID");
        let Some(release_bundle_id) = trimmed_env("WAAL_RELEASE_BUNDLE_ID") else {
            if release_profile {
                panic!(
                    "WAAL_RELEASE_BUNDLE_ID must be set for release diagnostics identity separation"
                );
            }
            return MacosIdentity {
                bundle_id,
                production_bundle_id: String::new(),
                non_production_identity: true,
            };
        };
        validate_non_development_bundle_id(&release_bundle_id, "WAAL_RELEASE_BUNDLE_ID");
        if bundle_id == release_bundle_id {
            panic!(
                "WAAL_DIAGNOSTICS_BUNDLE_ID must differ from WAAL_RELEASE_BUNDLE_ID for release diagnostics artifacts"
            );
        }
        return MacosIdentity {
            bundle_id,
            production_bundle_id: release_bundle_id,
            non_production_identity: true,
        };
    }

    let Some(bundle_id) = trimmed_env("WAAL_RELEASE_BUNDLE_ID") else {
        if release_profile && !development_release {
            panic!(
                "WAAL_RELEASE_BUNDLE_ID must be set for macOS release builds; use WAAL_DEVELOPMENT_RELEASE=1 only for local non-production release-profile bundles"
            );
        }
        return MacosIdentity {
            bundle_id: DEVELOPMENT_MACOS_BUNDLE_ID.to_string(),
            production_bundle_id: String::new(),
            non_production_identity: true,
        };
    };
    validate_non_development_bundle_id(&bundle_id, "WAAL_RELEASE_BUNDLE_ID");
    MacosIdentity {
        bundle_id: bundle_id.clone(),
        production_bundle_id: bundle_id,
        non_production_identity: false,
    }
}

fn validate_non_development_bundle_id(bundle_id: &str, env_name: &str) {
    if bundle_id == DEVELOPMENT_MACOS_BUNDLE_ID {
        panic!("{env_name} must not use the development bundle identifier");
    }
    if !valid_bundle_id(bundle_id) {
        panic!("{env_name} is not a valid bundle identifier");
    }
}

fn macos_team_id() -> String {
    let Some(team_id) = trimmed_env("WAAL_MACOS_TEAM_ID") else {
        if is_macos_release_profile() && !development_release_allowed() {
            panic!(
                "WAAL_MACOS_TEAM_ID must be set for macOS release builds; use WAAL_DEVELOPMENT_RELEASE=1 only for local non-production release-profile bundles"
            );
        }
        return String::new();
    };
    if !valid_team_id(&team_id) {
        panic!("WAAL_MACOS_TEAM_ID is not a valid Apple Team ID");
    }
    team_id
}

fn is_macos_release_profile() -> bool {
    env::var("PROFILE").as_deref() == Ok("release")
        && env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
}

fn development_release_allowed() -> bool {
    truthy_env("WAAL_DEVELOPMENT_RELEASE")
}

fn development_bundle_path_embedding_allowed() -> bool {
    truthy_env("WAAL_EMBED_DEVELOPMENT_MACOS_BUNDLE_PATH")
}

fn truthy_env(name: &str) -> bool {
    matches!(
        trimmed_env(name).as_deref(),
        Some("1" | "true" | "TRUE" | "yes" | "YES")
    )
}

fn development_bundle_path(
    macos_identity: &MacosIdentity,
    macos_team_id: &str,
    bundle_name: &str,
) -> String {
    if macos_identity.bundle_id != DEVELOPMENT_MACOS_BUNDLE_ID
        || !macos_team_id.is_empty()
        || !development_bundle_path_embedding_allowed()
    {
        return String::new();
    }

    if let Some(configured_path) = trimmed_env("WAAL_DEVELOPMENT_MACOS_BUNDLE_PATH") {
        return configured_path;
    }

    PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set"))
        .join("dist")
        .join(format!("{bundle_name}.app"))
        .to_string_lossy()
        .to_string()
}

fn trimmed_env(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn valid_bundle_id(value: &str) -> bool {
    value.len() <= 255
        && value.contains('.')
        && value
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(valid_bundle_id_byte))
}

fn valid_bundle_id_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'-'
}

fn valid_team_id(value: &str) -> bool {
    value.len() == 10
        && value
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

fn valid_git_sha1(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn valid_toolchain_version(value: &str) -> bool {
    let components = value.split('.').collect::<Vec<_>>();
    (2..=3).contains(&components.len())
        && components.into_iter().all(|component| {
            !component.is_empty() && component.bytes().all(|byte| byte.is_ascii_digit())
        })
}

fn metadata_component_env(name: &str) -> String {
    let value = trimmed_env(name).unwrap_or_else(|| "unknown".to_string());
    if !value
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        panic!("{name} contains characters that are unsafe in build metadata");
    }
    value
}

fn asset_fingerprint(path: &Path) -> String {
    let bytes = fs::read(path).unwrap_or_default();
    format!("{}-{:016x}", path.display(), fnv1a64(&bytes))
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}
