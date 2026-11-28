use crate::{autologin, desktop_shortcuts, macos_panel, models, single_instance, tray};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    ffi::{c_char, CString},
    sync::{mpsc, Mutex},
};
use zeroize::{Zeroize, Zeroizing};

#[path = "macos_native_input.rs"]
mod native_input;

// A validated edit can contain the saved account list, the original record,
// and the edited record, plus the command's own fields. Each snapshot can be
// as large as a loadable configuration. This bridge is local to the UI process.
pub(crate) const MAX_REQUEST_BYTES: usize = 4 * crate::storage::MAX_CONFIG_FILE_BYTES as usize;

static ACCOUNTS: Mutex<Vec<models::Account>> = Mutex::new(Vec::new());
thread_local! {
    static BINDINGS: RefCell<Option<desktop_shortcuts::AccountShortcuts>> = const { RefCell::new(None) };
}
#[link(name = "waal_native_ui", kind = "static")]
extern "C" {
    fn waal_ui_run(startup: *const c_char) -> i32;
    fn waal_ui_event(event: *const c_char) -> bool;
}

fn event(value: Value) -> bool {
    if let Ok(message) = CString::new(value.to_string()) {
        // Swift synchronously copies the message before returning.
        unsafe {
            return waal_ui_event(message.as_ptr());
        }
    }
    false
}

pub(super) fn run(
    tab: models::Tab,
    mode: macos_panel::Presentation,
    config: &models::AppConfig,
    ready: bool,
) -> Result<()> {
    let (tx, rx) = mpsc::channel();
    BINDINGS.with(|b| *b.borrow_mut() = desktop_shortcuts::AccountShortcuts::install(tx, None));
    *ACCOUNTS.lock().unwrap_or_else(|e| e.into_inner()) = config.accounts.clone();
    let mut view_config = serde_json::to_value(config)?;
    if !ready {
        crate::ui::accounts::native::block_mutations_for(
            crate::app::CONFIG_MUTATION_RECOVERY_REASON.to_owned(),
            true,
        );
    }
    set_storage_state(&mut view_config, ready, None);
    let initial_tab = match tab {
        models::Tab::Accounts => "accounts",
        models::Tab::Settings => "settings",
        #[cfg(feature = "diagnostics-ui")]
        models::Tab::Diagnose => "diagnose",
    };
    let startup = CString::new(json!({"config":view_config,"mode":mode.encode(),
        "tab":initial_tab,
        "title":if cfg!(feature="native-ui-preview") {"Windows App AutoLogin Preview"} else {"Windows App AutoLogin"},
        "status":sample_accessibility(),
        "closingReason":crate::app::SETTINGS_WINDOW_CLOSING_REASON,
        "accessibilityInstructions":crate::app::ACCESSIBILITY_SETTINGS_INSTRUCTIONS,
        "fullWindowHeight":crate::app::FULL_WINDOW_HEIGHT,
        "timing":{
            "statusPoll":crate::app::BRIDGED_UI_STATUS_POLL_INTERVAL.as_secs_f64(),
            "notice":crate::app::STATUS_MESSAGE_SECONDS,
            "accessibilityGrant":crate::app::ACCESSIBILITY_GRANTED_SECONDS,
            "initialRetry":crate::app::MONITOR_CONTROL_SAFETY_STOP_RETRY_INITIAL_INTERVAL.as_secs_f64(),
            "maximumRetry":crate::app::MONITOR_CONTROL_SAFETY_STOP_RETRY_MAX_INTERVAL.as_secs_f64(),
        },
        "preview":cfg!(feature="native-ui-preview")
    }).to_string())?;
    std::thread::Builder::new()
        .name("native-ui-shortcuts".into())
        .spawn(move || {
            while let Ok(action) = rx.recv() {
                if let tray::TrayCommand::OpenDesktopShortcut(id, chord) = action {
                    event(json!({"event":"shortcut","id":id,"chord":chord}));
                }
            }
        })?;
    // This is the authenticated UI child on the main thread. Its instance and
    // settings leases outlive the whole AppKit run loop.
    let result = unsafe { waal_ui_run(startup.as_ptr()) };
    BINDINGS.with(|b| b.borrow_mut().take());
    ensure!(result == 0, "Could not start the native interface");
    Ok(())
}

#[no_mangle]
extern "C" fn waal_native_start_controls() -> bool {
    // The inherited pipe buffers early requests until AppKit has installed its window.
    std::thread::Builder::new()
        .name("native-ui-controls".into())
        .spawn(read_controls)
        .is_ok()
}

fn read_controls() {
    use super::FullUiControlRead::*;
    let result = super::serve_full_ui_controls(
        &mut std::io::stdin().lock(),
        &mut std::io::stdout(),
        |command| match command {
            Show(models::Tab::Accounts) => event(json!({"event":"show","tab":"accounts"})),
            Show(models::Tab::Settings) => event(json!({"event":"show","tab":"settings"})),
            #[cfg(feature = "diagnostics-ui")]
            Show(models::Tab::Diagnose) => false,
            MacosPresentation(mode) => event(json!({"event":"mode","mode":mode.encode()})),
            ToggleMacosPanel(press, anchor) => event(
                json!({"event":"toggle","press":press,"mode":anchor.map(|a|macos_panel::Presentation::Panel(a).encode())}),
            ),
            Exit => event(json!({"event":"exit"})),
            Invalid | EndOfStream => false,
        },
    );
    if let Err(error) = result {
        tracing::warn!(%error, "Full UI control channel failed");
    }
}

fn set_storage_state(value: &mut Value, automation_ready: bool, mutation_block: Option<&str>) {
    let reason = mutation_block
        .or((!automation_ready).then_some(crate::app::CONFIG_MUTATION_RECOVERY_REASON));
    value["_automationReady"] = automation_ready.into();
    value["_storageReady"] = reason.is_none().into();
    value["_storageReason"] = reason.unwrap_or_default().into();
}

fn refresh_storage_state(value: &mut Value) {
    use crate::ui::accounts::native;
    // A settings read can itself report an outstanding recovery. Keep that
    // result even if a second filesystem sample no longer sees the marker.
    let ready = value["_storageReady"].as_bool() != Some(false)
        && native::ensure_automation_ready().is_ok();
    set_storage_state(value, ready, native::mutation_blocked_reason());
}

fn sample_accessibility() -> Value {
    // The permission prompt and status poll read independently. Number the
    // actual checks, since an older poll can still be reading other files.
    static SAMPLE: Mutex<u64> = Mutex::new(0);
    let mut sample = SAMPLE.lock().unwrap_or_else(|e| e.into_inner());
    let trusted = autologin::accessibility_is_trusted();
    *sample += 1;
    json!({"accessibility": trusted, "accessibilitySample": *sample})
}

fn status(include_storage: bool) -> Value {
    let state = single_instance::read_monitor_control_state();
    let mut result = sample_accessibility();
    result["known"] = state.is_some().into();
    result["stop"] = state.is_some_and(|s| s.toggle_requests_stop()).into();
    result["running"] = (state == Some(models::MonitorControlState::Running)).into();
    if include_storage {
        refresh_storage_state(&mut result);
    }
    #[cfg(feature = "diagnostics-ui")]
    if let Ok(Some(report)) = crate::debug_fill::read_last_fill_attempt_report() {
        result["lastFill"] = json!({"attempt": report.field("attempt_id"),
            "fields": report_fields(&report, crate::ui::diagnose::LAST_FILL_FIELDS)});
    }
    result
}

#[cfg(feature = "diagnostics-ui")]
fn report_fields<'a>(
    report: &'a crate::debug_fill::FillAttemptReport,
    keys: &[&'a str],
) -> Vec<(&'a str, &'a str)> {
    keys.iter()
        .map(|&key| (key, report.field(key).unwrap_or("")))
        .collect()
}

fn monitor_reply(
    stop: bool,
    request: impl FnMut(single_instance::MonitorControlCommand) -> Result<()>,
) -> Value {
    use single_instance::MonitorControlCommand::{Start, Stop};
    match crate::app::send_monitor_command_safely(if stop { Stop } else { Start }, request) {
        Ok(()) => json!({"stop": !stop}),
        Err((error, safety_error)) => {
            tracing::warn!(%error, ?safety_error, "Monitor command acknowledgement failed");
            let retry = safety_error.is_some();
            let message = if retry {
                "Monitor command was not acknowledged, and a safety stop could not be confirmed. Try Stop Monitor again."
            } else {
                "Monitor command was not acknowledged. The monitor was stopped safely."
            };
            json!({"stop":retry, "ambiguous":true, "retryStop":retry, "message":message})
        }
    }
}

fn request(cmd: Value, password: Option<Zeroizing<String>>) -> Result<Value> {
    let op = cmd["op"].as_str().context("Missing action")?;
    ensure!(
        password.is_none() || op == "accounts.save",
        "Unexpected password"
    );
    if let Some(action) = op.strip_prefix("phoneWizard.") {
        ensure!(
            objc2_foundation::MainThreadMarker::new().is_some(),
            "iPhone setup actions must run on the UI thread"
        );
        return crate::macos_native_phone::step(action, &cmd);
    }
    if op.starts_with("accounts.") {
        return crate::ui::accounts::native::handle(&cmd, password);
    }
    if op.starts_with("settings.") {
        return crate::macos_native_settings::handle(&cmd);
    }
    match op {
        #[cfg(feature = "diagnostics-ui")]
        "diagnostics.run" => {
            let output = std::panic::catch_unwind(crate::ui::diagnose::diagnosis_output)
                .map_err(|_| anyhow::anyhow!("Diagnostic failed: worker stopped unexpectedly"))?;
            Ok(json!({"output": output}))
        }
        #[cfg(feature = "diagnostics-ui")]
        "diagnostics.status" => {
            let config: models::AppConfig = serde_json::from_value(cmd["snapshot"].clone())?;
            let report = std::panic::catch_unwind(|| {
                crate::debug_fill::runtime_status_report(&config.settings, &config.accounts)
            })
            .map_err(|_| anyhow::anyhow!("Runtime status failed"))?;
            Ok(json!({"fields":report_fields(&report, crate::ui::diagnose::RUNTIME_STATUS_FIELDS)}))
        }
        "about" => {
            crate::about::show()?;
            Ok(json!({}))
        }
        "status" => Ok(status(cmd["storage"].as_bool() == Some(true))),
        "monitor" => {
            let stop = cmd["stop"]
                .as_bool()
                .context("Missing requested monitor state")?;
            if !stop {
                crate::ui::accounts::native::ensure_automation_ready()?;
            }
            Ok(monitor_reply(
                stop,
                single_instance::request_monitor_command,
            ))
        }
        "accessibility.request" => {
            autologin::request_accessibility_access_prompt();
            let mut reply = sample_accessibility();
            if reply["accessibility"] == false {
                reply["notice"] = crate::app::ACCESSIBILITY_MISSING_MESSAGE.into();
                reply["duration"] = crate::app::ACCESSIBILITY_MISSING_SECONDS.into();
            }
            Ok(reply)
        }
        "accessibility.settings" => {
            autologin::open_accessibility_settings().map_err(|error| {
                anyhow::anyhow!("Could not open Accessibility settings: {error}")
            })?;
            Ok(json!({}))
        }
        "reopen" => {
            single_instance::request_activation()?;
            Ok(json!({}))
        }
        "updates" => {
            single_instance::request_check_for_updates()?;
            Ok(json!({}))
        }
        _ => anyhow::bail!("Unknown interface action"),
    }
}

#[no_mangle]
extern "C" fn waal_native_bind_shortcuts(enabled: bool) -> *mut c_char {
    let accounts = ACCOUNTS.lock().unwrap_or_else(|e| e.into_inner());
    BINDINGS.with(|b| {
        b.borrow_mut()
            .as_mut()
            .and_then(|manager| manager.update(if enabled { &accounts } else { &[] }))
            .and_then(|message| CString::new(message).ok())
            .map(CString::into_raw)
            .unwrap_or(std::ptr::null_mut())
    })
}

// egui-winit prefers the layout's character and falls back to its physical key
// only when egui does not recognize that character.
#[no_mangle]
unsafe extern "C" fn waal_command_key(characters: *const c_char, scancode: u16) -> u8 {
    use eframe::egui::{gui_zoom::kb_shortcuts, Key};
    use winit::keyboard::{KeyCode, PhysicalKey};
    use winit::platform::scancode::PhysicalKeyExtScancode;
    let logical = (!characters.is_null())
        .then(|| unsafe { std::ffi::CStr::from_ptr(characters) })
        .and_then(|text| text.to_str().ok())
        .and_then(Key::from_name);
    let key = logical.or_else(|| match PhysicalKey::from_scancode(u32::from(scancode)) {
        PhysicalKey::Code(KeyCode::Equal) => Some(Key::Equals),
        PhysicalKey::Code(KeyCode::NumpadAdd) => Some(Key::Plus),
        PhysicalKey::Code(KeyCode::Minus | KeyCode::NumpadSubtract) => Some(Key::Minus),
        PhysicalKey::Code(KeyCode::Digit0 | KeyCode::Numpad0) => Some(Key::Num0),
        _ => crate::macos_shortcuts::shortcut_key_from_keycode(scancode)
            .and_then(|key| Key::from_name(key.encode_utf8(&mut [0; 4]))),
    });
    match key {
        Some(key)
            if key == kb_shortcuts::ZOOM_IN.logical_key
                || key == kb_shortcuts::ZOOM_IN_SECONDARY.logical_key =>
        {
            b'+'
        }
        Some(key) if key == kb_shortcuts::ZOOM_OUT.logical_key => b'-',
        Some(key) if key == kb_shortcuts::ZOOM_RESET.logical_key => b'0',
        Some(key) => match key.name().as_bytes() {
            [letter] if letter.is_ascii_alphabetic() => letter.to_ascii_lowercase(),
            _ => 0,
        },
        _ => 0,
    }
}

// The bridge is linked directly into the authorized child. JSON carries only
// non-secret fields. The caller owns the password buffer and scrubs it on return.
#[no_mangle]
extern "C" fn waal_main_window_width(email_width: f64) -> f64 {
    f64::from(crate::ui::accounts::main_window_width_for_email(
        email_width as f32,
    ))
}

#[no_mangle]
extern "C" fn waal_password_capacity() -> usize {
    crate::ui::accounts::PASSWORD_EDITOR_MAX_BYTES
}

#[no_mangle]
unsafe extern "C" fn waal_native_request(
    bytes: *const u8,
    len: usize,
    pw: *mut u8,
    pwlen: usize,
) -> *mut c_char {
    let result = (|| -> Result<Value> {
        ensure!(
            !bytes.is_null() && (1..=MAX_REQUEST_BYTES).contains(&len),
            "Invalid request"
        );
        ensure!(
            pwlen <= waal_password_capacity() && (pwlen == 0 || !pw.is_null()),
            "Invalid password input"
        );
        let cmd = serde_json::from_slice(std::slice::from_raw_parts(bytes, len))?;
        let secret = if pwlen == 0 {
            None
        } else {
            let input = std::slice::from_raw_parts_mut(pw, pwlen);
            let copy = std::str::from_utf8(input).map(|value| Zeroizing::new(value.to_owned()));
            input.zeroize();
            Some(copy.context("Invalid password encoding")?)
        };
        let mut value = request(cmd, secret)?;
        if let Some(config) = value.get_mut("config") {
            let model: models::AppConfig = serde_json::from_value(config.clone())?;
            *ACCOUNTS.lock().unwrap_or_else(|e| e.into_inner()) = model.accounts;
            refresh_storage_state(config);
        }
        Ok(value)
    })();
    let response = result.unwrap_or_else(|error| json!({"error":error.to_string()}));
    CString::new(response.to_string())
        .map(CString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
unsafe extern "C" fn waal_native_free(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(CString::from_raw(ptr));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use single_instance::MonitorControlCommand::{Start, Stop};

    #[cfg(feature = "diagnostics-ui")]
    #[test]
    fn diagnostic_rows_follow_the_renderer_field_list_including_missing_values() {
        let report = crate::debug_fill::FillAttemptReport {
            fields: vec![
                ("internal".into(), "omitted".into()),
                ("fill_status".into(), "fixture".into()),
            ],
            success: true,
            failure_reason: None,
        };
        assert_eq!(
            report_fields(&report, &["missing", "fill_status"]),
            [("missing", ""), ("fill_status", "fixture")]
        );
    }

    #[cfg(not(feature = "diagnostics-ui"))]
    #[test]
    fn ordinary_interface_has_no_diagnostic_actions() {
        for op in ["diagnostics.status", "diagnostics.run"] {
            assert_eq!(
                request(json!({"op": op}), None).unwrap_err().to_string(),
                "Unknown interface action"
            );
        }
    }

    #[test]
    fn command_keys_respect_the_layout_before_using_mac_key_positions() {
        for (text, code, expected) in [
            ("=", 24, b'+'),
            ("+", 30, b'+'),
            ("−", 27, b'-'),
            ("0", 82, b'0'),
            (")", 29, b'0'),
            ("_", 27, b'-'),
            ("", 69, b'+'),
            ("", 24, b'+'),
            ("A", 24, b'a'),
            ("?", 29, 0),
            ("Y", 6, b'y'),
            ("z", 16, b'z'),
            ("н", 16, b'y'),
            ("я", 6, b'z'),
            ("A", 16, b'a'),
            ("", 0, b'a'),
            ("ф", 0, b'a'),
            ("и", 11, b'b'),
            ("а", 3, b'f'),
            ("р", 4, b'h'),
            ("ц", 13, b'w'),
            ("f", 11, b'f'),
            ("?", 4, 0),
        ] {
            let text = CString::new(text).unwrap();
            assert_eq!(unsafe { waal_command_key(text.as_ptr(), code) }, expected);
        }
    }

    #[test]
    fn native_storage_status_replaces_and_clears_the_reported_reason() {
        let mut status = json!({});
        set_storage_state(
            &mut status,
            false,
            Some("Storage recovery requires a restart"),
        );
        assert_eq!(status["_automationReady"], false);
        assert_eq!(status["_storageReady"], false);
        assert_eq!(
            status["_storageReason"],
            "Storage recovery requires a restart"
        );
        set_storage_state(&mut status, true, Some("Cannot save settings"));
        assert_eq!(status["_automationReady"], true);
        assert_eq!(status["_storageReady"], false);
        set_storage_state(&mut status, false, None);
        assert_eq!(status["_automationReady"], false);
        assert_eq!(status["_storageReady"], false);
        set_storage_state(&mut status, true, None);
        assert_eq!(status["_storageReady"], true);
        assert_eq!(status["_storageReason"], "");
    }

    #[test]
    fn native_monitor_uses_acknowledged_intent_and_cancels_deferred_start() {
        let mut commands = Vec::new();
        let mut acknowledge = |cmd| {
            commands.push(cmd);
            Ok(())
        };
        assert_eq!(monitor_reply(false, &mut acknowledge)["stop"], true);
        assert_eq!(monitor_reply(true, &mut acknowledge)["stop"], false);
        assert_eq!(commands, [Start, Stop]);
    }

    #[test]
    fn native_ambiguous_start_requires_a_confirmed_stop() {
        for stop_fails in [false, true] {
            let mut commands = Vec::new();
            let result = monitor_reply(false, |cmd| {
                commands.push(cmd);
                if cmd == Start || stop_fails {
                    anyhow::bail!("missing acknowledgement");
                }
                Ok(())
            });
            assert_eq!(commands, [Start, Stop]);
            assert_eq!(result["ambiguous"], true);
            assert_eq!(result["stop"], stop_fails);
            assert_eq!(result["retryStop"], stop_fails);
        }
    }
}
