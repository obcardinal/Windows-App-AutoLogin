//! Commands from the in-process AppKit account editor, after the normal UI bootstrap.
use super::{
    execute_account_transaction, remote_pc_import, run_account_toggle_batch,
    run_account_toggle_job, run_account_transaction_job, signal_account_toggle_recovery_block,
    toggle_account_transaction, validate_authoritative_account_toggle, AccountToggleBatchResult,
    AccountToggleCompletion, AccountToggleIntent, AccountToggleJobResult,
    AccountTransactionCompletion, AccountTransactionIntent, AccountTransactionResult,
    DesktopSelection,
};
use crate::app::{SettingsMutationGuard, CONFIG_MUTATION_RECOVERY_REASON};
use crate::macos_ax::desktops::{device_choices, DesktopLaunch, DeviceChoice};
use crate::macos_ax::remote_pc_info::SessionRemotePc;
use crate::models::{Account, AppConfig};
use crate::{macos_lock_screen, single_instance, storage};
use anyhow::{anyhow, bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::ffi::{c_char, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use uuid::Uuid;
use zeroize::Zeroizing;

static MUTATIONS_BLOCKED: OnceLock<String> = OnceLock::new();
// A lost save acknowledgement blocks further edits. A recovery failure also
// blocks automation for this process, even if its on-disk marker disappears.
static STORAGE_RECOVERY_BLOCKED: AtomicBool = AtomicBool::new(false);
static ACTIVE_LOOKUP: Mutex<Option<Uuid>> = Mutex::new(None);

#[no_mangle]
extern "C" fn waal_shortcut_key(code: u16, modifiers: u8) -> u8 {
    crate::macos_shortcuts::shortcut_key_from_keycode(code)
        .and_then(|key| crate::models::DesktopShortcut::new(modifiers, key))
        .map_or(0, |chord| chord.key as u8)
}

// Swift lends the host's UTF-8 bytes for the duration of the call.
#[no_mangle]
unsafe extern "C" fn waal_remote_pc_needs_lookup(bytes: *const u8, length: usize) -> bool {
    if bytes.is_null() || length == 0 {
        return true;
    }
    std::str::from_utf8(unsafe { std::slice::from_raw_parts(bytes, length) })
        .map_or(true, remote_pc_import::needs_lookup)
}

pub(crate) fn block_mutations_for(reason: String, recovery_pending: bool) {
    if recovery_pending {
        STORAGE_RECOVERY_BLOCKED.store(true, Ordering::Release);
    }
    let _ = MUTATIONS_BLOCKED.set(reason);
}

pub(crate) fn mutation_blocked_reason() -> Option<&'static str> {
    MUTATIONS_BLOCKED.get().map(String::as_str)
}

fn recovery_clear() -> bool {
    matches!(storage::pending_storage_recovery_is_clear(), Ok(true))
        && matches!(storage::storage_recovery_block_is_clear(), Ok(true))
}

pub(crate) fn ensure_mutations_ready() -> Result<()> {
    if let Some(reason) = mutation_blocked_reason() {
        bail!("{reason}");
    }
    ensure_automation_ready()
}

pub(crate) fn ensure_automation_ready() -> Result<()> {
    ensure!(
        !STORAGE_RECOVERY_BLOCKED.load(Ordering::Acquire) && recovery_clear(),
        CONFIG_MUTATION_RECOVERY_REASON
    );
    Ok(())
}

/// Selection changes arrive on the AppKit main thread, even while the serial
/// worker is waiting on Windows App. A nil pointer clears the active lookup.
/// SAFETY: the caller lends exactly 36 readable bytes for a UUID, or none.
#[no_mangle]
pub(crate) unsafe extern "C" fn waal_native_select_lookup(bytes: *const u8, length: usize) {
    let id = if length == 36 && !bytes.is_null() {
        let text = unsafe { std::slice::from_raw_parts(bytes, length) };
        Uuid::try_parse_ascii(text).ok()
    } else {
        None
    };
    *ACTIVE_LOOKUP.lock().unwrap_or_else(|e| e.into_inner()) = id;
}

fn reply(config: AppConfig, warning: Option<String>) -> Value {
    let mut value = json!({ "config": config });
    if let Some(warning) = warning {
        value["warning"] = warning.into();
    }
    value
}

pub(crate) fn handle(command: &Value, password: Option<Zeroizing<String>>) -> Result<Value> {
    let operation = command["op"].as_str().context("Missing account action")?;
    ensure!(
        password.is_none() || operation == "accounts.save",
        "Unexpected password"
    );
    match operation {
        "accounts.list" => Ok(reply(storage::load_config()?, None)),
        "accounts.devices" => {
            let choices = device_choices()?;
            let encode = |group: &[DeviceChoice]| {
                group.iter().map(|choice| json!({
                    "id":choice.id,"name":choice.name,"owner":choice.owner,"title":choice.picker_label(group),
                    "remote_pc":choice.remote_pc,"ambiguous":choice.ambiguous
                })).collect::<Vec<_>>()
            };
            Ok(json!({
                "open":encode(&choices.open),
                "saved":encode(&choices.saved),
                "notices":choices.notices
            }))
        }
        "accounts.screenPermission" => {
            let request = command["request"]
                .as_bool()
                .context("Missing permission intent")?;
            let granted = if request && command["selection"].as_bool() == Some(true) {
                macos_lock_screen::request_screen_recording_for_reconnect()
            } else if request {
                macos_lock_screen::request_screen_recording_on_opt_in()
            } else {
                macos_lock_screen::screen_recording_allowed()
            };
            Ok(json!({"granted":granted, "supported":macos_lock_screen::supported()}))
        }
        "accounts.remotePC" => {
            let account = account_value(command, "account")?;
            ensure!(account.has_vm_device(), "Choose a desktop first.");
            let lookup = Uuid::parse_str(command["lookup"].as_str().context("Missing lookup")?)?;
            let cancelled =
                || *ACTIVE_LOOKUP.lock().unwrap_or_else(|e| e.into_inner()) != Some(lookup);
            ensure!(!cancelled(), "Cancelled.");
            let mut handoff_pid = None;
            if !remote_pc_import::needs_lookup(&account.remote_pc) {
                return Ok(json!({}));
            }
            let remote_result = remote_pc_import::read_remote_pc(&account, cancelled, |pid| {
                handoff_pid = Some(pid)
            });
            ensure!(!cancelled(), "Cancelled.");
            let (host, confirm) = match remote_result {
                Err(error) => {
                    return Ok(json!({"notice":error.to_string(),"handoff_pid":handoff_pid}))
                }
                Ok(remote) => match remote {
                    SessionRemotePc::Selected(host) => (host, false),
                    SessionRemotePc::OpenDialog(host) => (host, true),
                },
            };
            Ok(json!({"remote_pc":host,"confirm":confirm,"handoff_pid":handoff_pid}))
        }
        "accounts.save" | "accounts.delete" | "accounts.setEnabled" => {
            ensure_mutations_ready()?;
            perform_mutation(command, password, storage::load_config()?)
        }
        _ => bail!("Unknown account action"),
    }
}

// Preflight uses the editor's optimistic account snapshot and never opens credential
// storage. Carbon shortcut probes must run on the main thread while bindings are suspended.
#[no_mangle]
unsafe extern "C" fn waal_validate_account_input(bytes: *const u8, length: usize) -> *mut c_char {
    let result = (|| -> Result<()> {
        ensure!(
            !bytes.is_null() && (1..=crate::macos_native_ui::MAX_REQUEST_BYTES).contains(&length),
            "Invalid account input"
        );
        let command: Value =
            serde_json::from_slice(unsafe { std::slice::from_raw_parts(bytes, length) })?;
        validate_input(&command, crate::macos_shortcuts::check_available)
    })();
    result.err().map_or(std::ptr::null_mut(), native_error)
}

fn validate_input(
    command: &Value,
    check_available: impl FnOnce(crate::models::DesktopShortcut) -> Result<()>,
) -> Result<()> {
    let account = account_value(command, "account")?;
    let accounts: Vec<Account> = serde_json::from_value(command["accounts"].clone())?;
    if matches!(command["kind"].as_str(), Some("delete" | "toggleIdentity")) {
        super::required_account_index(&accounts, &account.id).map_err(anyhow::Error::msg)?;
        return Ok(());
    }
    if command["kind"] == "enable" {
        return validate_authoritative_account_toggle(
            &AppConfig {
                accounts,
                ..Default::default()
            },
            &account,
            true,
        )
        .map_err(anyhow::Error::msg);
    }
    let previous = accounts.iter().find(|saved| saved.id == account.id);
    let shortcut_only = command["kind"] == "shortcut";
    if !shortcut_only {
        ensure!(!account.username.trim().is_empty(), "Email is required");
        let original: Option<Account> = serde_json::from_value(command["original"].clone())?;
        super::validate_save_snapshot(&account.id, original.as_ref(), &accounts)
            .map_err(anyhow::Error::msg)?;
    }
    super::validate_desktop_shortcut(&account, &accounts).map_err(anyhow::Error::msg)?;
    if let Some(shortcut) = account.desktop_shortcut.filter(|chord| {
        shortcut_only || Some(*chord) != previous.and_then(|saved| saved.desktop_shortcut)
    }) {
        check_available(shortcut)?;
    }
    if shortcut_only {
        return Ok(());
    }
    super::editor_remote_pc(&account).map_err(anyhow::Error::msg)?;
    let bytes = command["passwordBytes"]
        .as_u64()
        .context("Missing password input length")?;
    ensure!(
        bytes <= super::PASSWORD_EDITOR_MAX_BYTES as u64,
        "Password exceeds the supported length"
    );
    super::validate_save_credentials(
        &account,
        &accounts,
        previous.is_some(),
        bytes != 0,
        |saved| saved.enabled,
    )
    .map_err(anyhow::Error::msg)
}

fn account_value(command: &Value, key: &str) -> Result<Account> {
    serde_json::from_value(command.get(key).context("Missing account")?.clone())
        .map_err(|_| anyhow!("Invalid account"))
}

fn account_id(command: &Value) -> Result<&str> {
    command["id"].as_str().context("Missing account ID")
}

struct PreparedDesktop {
    launch: DesktopLaunch,
    from_shortcut: bool,
}

fn launch_plan<'a>(command: &Value, accounts: &'a [Account]) -> Result<DesktopSelection<'a>> {
    let id = account_id(command)?;
    let shortcut = match command["op"].as_str() {
        Some("shortcut") => Some(
            crate::models::DesktopShortcut::deserialize_optional(&command["chord"])?
                .context("Invalid shortcut")?,
        ),
        Some("accounts.enter") => None,
        _ => bail!("Unknown desktop action"),
    };
    super::select_desktop(accounts, id, shortcut).map_err(anyhow::Error::msg)
}

fn native_error(error: anyhow::Error) -> *mut c_char {
    CString::new(error.to_string().replace('\0', "�"))
        .expect("error has no embedded NUL")
        .into_raw()
}

// Resolve only the model displayed when the user clicked. This runs on the UI
// thread and does not read storage, request permission, or open a desktop.
#[no_mangle]
unsafe extern "C" fn waal_prepare_desktop(
    bytes: *const u8,
    length: usize,
    plan: *mut *mut PreparedDesktop,
    needs_editor: *mut bool,
) -> *mut c_char {
    let result = (|| -> Result<()> {
        ensure!(
            !plan.is_null() && !needs_editor.is_null(),
            "Missing desktop result"
        );
        unsafe {
            *plan = std::ptr::null_mut();
            *needs_editor = false;
        }
        ensure!(
            !bytes.is_null() && (1..=crate::macos_native_ui::MAX_REQUEST_BYTES).contains(&length),
            "Invalid desktop request"
        );
        let mut command: Value =
            serde_json::from_slice(unsafe { std::slice::from_raw_parts(bytes, length) })?;
        let visible = command
            .get_mut("accounts")
            .context("Missing visible accounts")?
            .take();
        let accounts: Vec<Account> =
            serde_json::from_value(visible).context("Missing or invalid visible accounts")?;
        match launch_plan(&command, &accounts)? {
            DesktopSelection::Open(launch) => {
                let prepared = PreparedDesktop {
                    launch,
                    from_shortcut: command["op"] == "shortcut",
                };
                unsafe { *plan = Box::into_raw(Box::new(prepared)) };
            }
            DesktopSelection::Edit(_) => unsafe { *needs_editor = true },
            DesktopSelection::Skip => (),
        }
        Ok(())
    })();
    result.err().map_or(std::ptr::null_mut(), native_error)
}

// The caller transfers each successful plan here exactly once on its launch
// queue. No subsequent settings write can change its already resolved target.
#[no_mangle]
unsafe extern "C" fn waal_open_prepared_desktop(plan: *mut PreparedDesktop) -> *mut c_char {
    if plan.is_null() {
        return native_error(anyhow!("Missing desktop selection"));
    }
    let prepared = unsafe { Box::from_raw(plan) };
    let result = (|| {
        if prepared.from_shortcut {
            ensure_automation_ready()?;
        }
        ensure!(
            crate::autologin::accessibility_is_trusted(),
            "Allow Accessibility to open a desktop."
        );
        prepared.launch.open()
    })();
    result.err().map_or(std::ptr::null_mut(), native_error)
}

fn changed_toggle_intents(
    command: &Value,
    config: &AppConfig,
    current: impl Fn(u64) -> bool,
) -> Result<Vec<AccountToggleIntent>> {
    let intents = command["intents"]
        .as_array()
        .context("Missing account toggles")?;
    let mut changed = Vec::new();
    for intent in intents {
        let sequence = intent["sequence"]
            .as_u64()
            .context("Missing toggle order")?;
        // A newer click can arrive after AppKit submits the batch but before
        // the serialized writer starts. A Save/Delete barrier keeps its token current.
        if !current(sequence) {
            continue;
        }
        let intent = AccountToggleIntent {
            account_id: intent["id"].as_str().context("Missing account ID")?.into(),
            sequence,
            enabled: intent["enabled"]
                .as_bool()
                .context("Missing enabled state")?,
        };
        if intent.needs_processing(&config.accounts) {
            changed.push(intent);
        }
    }
    Ok(changed)
}

fn perform_mutation(
    command: &Value,
    password: Option<Zeroizing<String>>,
    config: AppConfig,
) -> Result<Value> {
    // Determine the intent before quiescing. The callback re-reads the config
    // under the supervisor's acknowledged mutation gate before the first write.
    let intent = match command["op"].as_str() {
        Some("accounts.save") => {
            let mut account = account_value(command, "account")?;
            let existing = command["existing"]
                .as_bool()
                .context("Missing editor state")?;
            let original = if existing {
                Some(Box::new(account_value(command, "original")?))
            } else {
                ensure!(
                    Uuid::parse_str(&account.id).is_ok(),
                    "Invalid new account ID"
                );
                None
            };
            if let Err(message) =
                super::validate_save_snapshot(&account.id, original.as_deref(), &config.accounts)
            {
                return Ok(reply(config, Some(message.into())));
            }
            account.remote_pc = super::editor_remote_pc(&account).map_err(anyhow::Error::msg)?;
            ensure!(
                password
                    .as_ref()
                    .is_none_or(|p| p.len() <= super::PASSWORD_EDITOR_MAX_BYTES),
                "Password exceeds the supported length"
            );
            AccountTransactionIntent::Save {
                sequence: 0,
                account,
                original,
                password,
            }
        }
        Some("accounts.delete") => {
            let id = account_id(command)?;
            if let Err(error) = super::required_account_index(&config.accounts, id) {
                return Ok(reply(config, Some(error.to_string())));
            }
            AccountTransactionIntent::Delete {
                sequence: 0,
                account_id: id.into(),
            }
        }
        Some("accounts.setEnabled") => {
            let changed = match changed_toggle_intents(command, &config, native_toggle_current) {
                Ok(intents) => intents,
                Err(error) => return Ok(reply(config, Some(error.to_string()))),
            };
            if changed.is_empty() {
                return Ok(reply(config, None));
            }
            let result = complete_toggles(
                config,
                changed,
                run_native_toggle_job,
                native_toggle_current,
            );
            return Ok(toggle_reply(result));
        }
        _ => bail!("Unknown account update"),
    };
    let completed = run_account_transaction_job(
        SettingsMutationGuard::for_supervised_native_worker(),
        true,
        single_instance::request_settings_mutation_begin,
        single_instance::request_config_reload,
        recovery_clear,
        || match storage::load_config() {
            Ok(current) if current == config && recovery_clear() => {
                execute_account_transaction(current, intent)
            }
            snapshot => AccountTransactionResult {
                config: snapshot.unwrap_or_else(|_| config.clone()),
                status: Some("Configuration changed. Reopen the editor.".into()),
                applied: false,
                refresh_passwords: false,
                recovery_pending: !recovery_clear(),
            },
        },
        || signal_account_toggle_recovery_block(true),
    );
    match completed {
        AccountTransactionCompletion::BeginFailed { status } => {
            block_mutations_for(super::ACCOUNT_TOGGLE_BEGIN_FAILED_REASON.to_owned(), false);
            Ok(reply(config, Some(status)))
        }
        AccountTransactionCompletion::Finished(result) => Ok(transaction_reply(result)),
    }
}

// The worker owns the authoritative snapshot even when an editor was stale.
// Deliver it with the warning so the next editor starts from the current row.
fn transaction_reply(result: super::AccountTransactionJobResult) -> Value {
    if let Some(reason) = result.blocked_reason {
        block_mutations_for(reason, result.recovery_pending);
    }
    let message = result
        .status
        .or_else(|| (!result.applied).then(|| "Account change could not be saved".into()));
    let mut response = reply(result.config, message);
    if result.recovery_pending && !result.recovery_signal_confirmed {
        crate::macos_native_settings::require_recovery_confirmation(&mut response);
    }
    response
}

unsafe extern "C" {
    fn waal_native_toggle_current(sequence: u64) -> bool;
}

fn native_toggle_current(sequence: u64) -> bool {
    // AppKit synchronizes the token independently of its windows and main loop.
    unsafe { waal_native_toggle_current(sequence) }
}

fn complete_toggles(
    mut config: AppConfig,
    mut intents: Vec<AccountToggleIntent>,
    mut run: impl FnMut(&AppConfig, &[AccountToggleIntent]) -> AccountToggleCompletion,
    current: impl Fn(u64) -> bool,
) -> AccountToggleJobResult {
    let mut applied_prefix = false;
    loop {
        let mut result = match run(&config, &intents) {
            AccountToggleCompletion::BeginFailed { status } => {
                return AccountToggleJobResult {
                    config,
                    status: Some(status),
                    applied: applied_prefix,
                    failed_intent: None,
                    recovery_pending: false,
                    recovery_signal_confirmed: true,
                    blocked_reason: Some(super::ACCOUNT_TOGGLE_BEGIN_FAILED_REASON.into()),
                }
            }
            AccountToggleCompletion::Finished(result) => result,
        };
        applied_prefix |= result.applied;
        result.applied = applied_prefix;
        let retry = !result.recovery_pending && result.blocked_reason.is_none();
        if retry {
            if let Some(failed) = &result.failed_intent {
                intents.retain(|intent| {
                    intent.sequence > failed.sequence
                        && current(intent.sequence)
                        && intent.pending_after_failure(&result.config.accounts)
                });
                if !intents.is_empty() {
                    config = result.config;
                    continue;
                }
            }
        }
        return result;
    }
}

fn toggle_reply(result: AccountToggleJobResult) -> Value {
    let mut response = reply(result.config, result.status);
    if let Some(reason) = result.blocked_reason {
        block_mutations_for(reason, result.recovery_pending);
    } else if let Some(failed) = result.failed_intent {
        response["failedToggleSequence"] = failed.sequence.into();
    }
    if result.recovery_pending && !result.recovery_signal_confirmed {
        crate::macos_native_settings::require_recovery_confirmation(&mut response);
    }
    response
}

fn run_native_toggle_job(
    config: &AppConfig,
    intents: &[AccountToggleIntent],
) -> AccountToggleCompletion {
    run_account_toggle_job(
        SettingsMutationGuard::for_supervised_native_worker(),
        true,
        single_instance::request_settings_mutation_begin,
        single_instance::request_config_reload,
        recovery_clear,
        || {
            let snapshot = match storage::load_config() {
                Ok(current) if &current == config && recovery_clear() => current,
                other => {
                    return AccountToggleBatchResult {
                        config: other.unwrap_or_else(|_| config.clone()),
                        status: Some("Configuration changed. Reopen the editor.".into()),
                        applied: false,
                        failed_intent: None,
                        config_durability_warning: false,
                        journal_cleanup_warning: false,
                    }
                }
            };
            let (_, rx) = std::sync::mpsc::channel();
            run_account_toggle_batch(
                snapshot,
                // The supervisor may have been busy draining a previous operation.
                intents
                    .iter()
                    .filter(|intent| native_toggle_current(intent.sequence))
                    .cloned()
                    .collect(),
                rx,
                std::time::Duration::ZERO,
                std::time::Duration::ZERO,
                |config, index, intent| {
                    validate_authoritative_account_toggle(
                        config,
                        &config.accounts[index],
                        intent.enabled,
                    )?;
                    toggle_account_transaction(
                        config,
                        index,
                        intent.enabled,
                        storage::begin_account_enabled_toggle_journal,
                        storage::mark_account_enabled_toggle_committed_journal,
                        storage::save_config,
                        storage::clear_pending_storage_operation,
                    )
                },
            )
        },
        || signal_account_toggle_recovery_block(true),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::DesktopShortcut;

    #[test]
    fn toggle_successors_preserve_only_current_unattempted_choices() {
        // An applied change, a rejection, a revoked tail click, and a still-current choice.
        let config = AppConfig {
            accounts: (1..=4)
                .map(|n| Account::new(&format!("user{n}@example.test")))
                .collect(),
            ..Default::default()
        };
        let intents: Vec<_> = config
            .accounts
            .iter()
            .enumerate()
            .map(|(i, account)| AccountToggleIntent {
                sequence: i as u64 + 1,
                account_id: account.id.clone(),
                enabled: false,
            })
            .collect();
        for (recovery, blocked, last_fails) in [
            (false, false, false),
            (false, false, true),
            (true, true, false),
            (false, true, false),
        ] {
            let mut attempts = Vec::new();
            let result = complete_toggles(
                config.clone(),
                intents.clone(),
                |snapshot, submitted| {
                    let mut snapshot = snapshot.clone();
                    attempts.push(
                        submitted
                            .iter()
                            .map(|intent| intent.sequence)
                            .collect::<Vec<_>>(),
                    );
                    let first_batch = attempts.len() == 1;
                    let failed = if first_batch {
                        snapshot.accounts[0].enabled = false;
                        Some(intents[1].clone())
                    } else if last_fails {
                        Some(intents[3].clone())
                    } else {
                        snapshot.accounts[3].enabled = false;
                        None
                    };
                    AccountToggleCompletion::Finished(AccountToggleJobResult {
                        config: snapshot,
                        status: failed.as_ref().map(|_| "Rejected click".to_owned()),
                        applied: first_batch || !last_fails,
                        failed_intent: failed,
                        recovery_pending: recovery,
                        recovery_signal_confirmed: !recovery,
                        blocked_reason: blocked.then(|| "Unavailable".into()),
                    })
                },
                |sequence| sequence != 3,
            );
            assert!(!result.config.accounts[0].enabled);
            assert!(result.config.accounts[1].enabled && result.config.accounts[2].enabled);
            if blocked {
                assert_eq!(attempts, [vec![1, 2, 3, 4]]);
                assert!(result.config.accounts[3].enabled);
            } else {
                assert_eq!(attempts, [vec![1, 2, 3, 4], vec![4]]);
                assert_eq!(result.config.accounts[3].enabled, last_fails);
                let response = toggle_reply(result);
                assert_eq!(
                    response["failedToggleSequence"].as_u64(),
                    last_fails.then_some(4)
                );
                assert_eq!(
                    response["warning"].as_str(),
                    last_fails.then_some("Rejected click")
                );
            }
        }
    }

    #[test]
    fn failure_to_begin_a_toggle_successor_keeps_the_committed_prefix() {
        let config = AppConfig {
            accounts: (1..=3)
                .map(|n| Account::new(&format!("user{n}@example.test")))
                .collect(),
            ..Default::default()
        };
        let intents: Vec<_> = config
            .accounts
            .iter()
            .enumerate()
            .map(|(i, a)| AccountToggleIntent {
                sequence: i as u64 + 1,
                account_id: a.id.clone(),
                enabled: false,
            })
            .collect();
        let result = complete_toggles(
            config,
            intents,
            |snapshot, choices| {
                if choices.len() == 1 {
                    assert_eq!(choices[0].sequence, 3);
                    return AccountToggleCompletion::BeginFailed {
                        status: "Could not pause Monitor".into(),
                    };
                }
                let mut config = snapshot.clone();
                config.accounts[0].enabled = false;
                AccountToggleCompletion::Finished(AccountToggleJobResult {
                    config,
                    applied: true,
                    failed_intent: Some(choices[1].clone()),
                    status: Some("Rejected".into()),
                    recovery_pending: false,
                    recovery_signal_confirmed: true,
                    blocked_reason: None,
                })
            },
            |_| true,
        );
        assert!(result.applied);
        assert!(!result.config.accounts[0].enabled);
        assert!(result.config.accounts[1].enabled && result.config.accounts[2].enabled);
        assert_eq!(result.status.as_deref(), Some("Could not pause Monitor"));
        assert!(result.blocked_reason.is_some() && result.failed_intent.is_none());
    }

    #[test]
    fn row_identity_preflight_rejects_ambiguous_empty_and_missing_ids_without_side_effects() {
        for kind in ["delete", "toggleIdentity"] {
            let mut account = Account::new("one@example.test");
            let check = |account: &Account, accounts: &[Account]| {
                validate_input(
                    &json!({"kind":kind, "account":account, "accounts":accounts}),
                    |_| panic!("identity preflight must only resolve the selected ID"),
                )
            };
            assert!(check(&account, std::slice::from_ref(&account)).is_ok());
            assert_eq!(
                check(&account, &[]).unwrap_err().to_string(),
                "Account no longer exists"
            );
            assert_eq!(
                check(&account, &[account.clone(), account.clone()])
                    .unwrap_err()
                    .to_string(),
                "This account cannot be identified uniquely"
            );
            account.id.clear();
            assert_eq!(
                check(&account, std::slice::from_ref(&account))
                    .unwrap_err()
                    .to_string(),
                "Missing account ID"
            );
        }
    }

    #[test]
    fn removed_account_in_a_batch_does_not_drop_the_other_switch_changes() {
        let first = Account::new("first@example.test");
        let second = Account::new("second@example.test");
        let batch = json!({"intents": [
            {"id": "previously-deleted", "sequence": 1, "enabled": false},
            {"id": first.id, "sequence": 2, "enabled": false},
            {"id": second.id, "sequence": 3, "enabled": true}
        ]});
        let config = AppConfig {
            accounts: vec![first.clone(), second],
            ..Default::default()
        };
        let intents = changed_toggle_intents(&batch, &config, |_| true).unwrap();
        assert_eq!(intents.len(), 1);
        assert_eq!(intents[0].account_id, first.id);
        assert!(!intents[0].enabled);
        assert_eq!(intents[0].sequence, 2);
    }

    #[test]
    fn one_invalid_toggle_identity_does_not_discard_valid_clicks_in_the_same_batch() {
        for empty_id in [false, true] {
            let first = Account::new("first@example.test");
            let last = Account::new("last@example.test");
            let mut ambiguous = Account::new("other@example.test");
            if empty_id {
                ambiguous.id.clear();
            }
            ambiguous.enabled = false;
            let config = AppConfig {
                accounts: vec![
                    first.clone(),
                    ambiguous.clone(),
                    ambiguous.clone(),
                    last.clone(),
                ],
                ..Default::default()
            };
            let batch = json!({"intents": [
                {"id": first.id, "sequence": 1, "enabled": false},
                {"id": ambiguous.id, "sequence": 2, "enabled": false},
                {"id": last.id, "sequence": 3, "enabled": false}
            ]});
            let intents = changed_toggle_intents(&batch, &config, |_| true).unwrap();
            let mut writes = Vec::new();
            let mut failures = Vec::new();
            let result = complete_toggles(
                config,
                intents,
                |snapshot, submitted| {
                    let (_, rx) = std::sync::mpsc::channel();
                    let outcome = run_account_toggle_batch(
                        snapshot.clone(),
                        submitted.to_vec(),
                        rx,
                        std::time::Duration::ZERO,
                        std::time::Duration::ZERO,
                        |config, index, intent| {
                            writes.push(intent.sequence);
                            let mut config = config.clone();
                            config.accounts[index].enabled = intent.enabled;
                            Ok(super::super::ToggleAccountOutcome {
                                config,
                                config_durability_warning: false,
                                journal_cleanup_warning: false,
                            })
                        },
                    );
                    if let Some(failed) = &outcome.failed_intent {
                        failures.push((failed.sequence, outcome.status.clone()));
                    }
                    AccountToggleCompletion::Finished(AccountToggleJobResult {
                        config: outcome.config,
                        status: outcome.status,
                        applied: outcome.applied,
                        failed_intent: outcome.failed_intent,
                        recovery_pending: false,
                        recovery_signal_confirmed: true,
                        blocked_reason: None,
                    })
                },
                |_| true,
            );
            let expected = if empty_id {
                "Missing account ID"
            } else {
                "This account cannot be identified uniquely"
            };
            assert_eq!(failures, [(2, Some(expected.to_owned()))]);
            assert_eq!(writes, [1, 3]);
            assert!(result.config.accounts.iter().all(|row| !row.enabled));
        }
    }

    #[test]
    fn queued_switch_reversal_skips_the_obsolete_write_unless_a_save_needs_it() {
        let first = Account::new("one@example.test");
        let second = Account::new("two@example.test");
        let waiting = json!({"intents": [
            {"id": first.id, "sequence": 1, "enabled": false},
            {"id": second.id, "sequence": 2, "enabled": false}
        ]});
        let last = json!({"intents": [{"id": first.id, "sequence": 3, "enabled": true}]});
        for intervening_save in [false, true] {
            let mut config = AppConfig {
                accounts: vec![first.clone(), second.clone()],
                ..Default::default()
            };
            let mut committed = Vec::new();
            for (index, batch) in [&waiting, &last].into_iter().enumerate() {
                let changes =
                    changed_toggle_intents(batch, &config, |seq| seq != 1 || intervening_save)
                        .unwrap();
                for intent in changes {
                    let row = config
                        .accounts
                        .iter_mut()
                        .find(|a| a.id == intent.account_id)
                        .unwrap();
                    row.enabled = intent.enabled;
                    committed.push(intent.sequence);
                }
                if index == 0 && intervening_save {
                    assert!(
                        !config.accounts[0].enabled,
                        "Save must observe the earlier click"
                    );
                }
            }
            let expected: &[u64] = if intervening_save { &[1, 2, 3] } else { &[2] };
            assert_eq!(committed, expected);
            assert!(config.accounts[0].enabled && !config.accounts[1].enabled);
        }
    }

    #[test]
    fn native_launch_resolves_shortcuts_and_enter_from_one_account_snapshot() {
        let mut account = Account::new("launch@example.test");
        account.vm_target = "Office".into();
        account.vm_profile = "Work".into();
        let chord = DesktopShortcut::new(DesktopShortcut::CONTROL, '1').unwrap();
        account.desktop_shortcut = Some(chord);
        let shortcut = json!({"op":"shortcut", "id":account.id, "chord":chord});
        let enter = json!({"op":"accounts.enter", "id":account.id});
        let mut config = AppConfig {
            accounts: vec![account.clone()],
            ..Default::default()
        };
        let mut empty_id = account.clone();
        empty_id.id.clear();
        let legacy = std::slice::from_ref(&empty_id);
        assert!(matches!(
            launch_plan(&json!({"op":"shortcut", "id":"", "chord":chord}), legacy).unwrap(),
            DesktopSelection::Skip
        ));
        assert_eq!(
            launch_plan(&json!({"op":"accounts.enter", "id":""}), legacy)
                .err()
                .unwrap()
                .to_string(),
            "Missing account ID"
        );
        for enabled in [false, true] {
            config.accounts[0].enabled = enabled;
            assert!(matches!(
                launch_plan(&shortcut, &config.accounts).unwrap(),
                DesktopSelection::Open(_)
            ));
            assert!(matches!(
                launch_plan(&enter, &config.accounts).unwrap(),
                DesktopSelection::Open(_)
            ));
        }
        config.accounts[0].desktop_shortcut = DesktopShortcut::new(DesktopShortcut::OPTION, '2');
        assert!(matches!(
            launch_plan(&shortcut, &config.accounts).unwrap(),
            DesktopSelection::Skip
        ));
        assert!(matches!(
            launch_plan(&enter, &config.accounts).unwrap(),
            DesktopSelection::Open(_)
        ));
        config.accounts[0].vm_target.clear();
        assert!(matches!(
            launch_plan(&enter, &config.accounts).unwrap(),
            DesktopSelection::Edit(_)
        ));
        config.accounts[0].desktop_shortcut = Some(chord);
        assert!(matches!(
            launch_plan(&shortcut, &config.accounts).unwrap(),
            DesktopSelection::Skip
        ));
        config.accounts = vec![account.clone(), account];
        assert!(matches!(
            launch_plan(&shortcut, &config.accounts).unwrap(),
            DesktopSelection::Skip
        ));
        assert!(launch_plan(&enter, &config.accounts).is_err());
        config.accounts.clear();
        assert!(matches!(
            launch_plan(&shortcut, &config.accounts).unwrap(),
            DesktopSelection::Skip
        ));
        assert!(matches!(
            launch_plan(&enter, &config.accounts).unwrap(),
            DesktopSelection::Skip
        ));
    }

    #[test]
    fn rejected_edit_and_delete_return_the_latest_account_list() {
        let original = Account::new("before@example.test");
        let mut updated = original.clone();
        updated.username = "changed@example.test".into();
        let config = AppConfig {
            accounts: vec![updated.clone()],
            ..Default::default()
        };
        let edit =
            json!({"op":"accounts.save", "existing":true, "account":original, "original":original});
        let stale = perform_mutation(&edit, None, config.clone()).unwrap();
        assert_eq!(stale["warning"], "This account changed. Reopen the editor.");
        assert_eq!(stale["config"]["accounts"], json!([updated]));

        let deleted = perform_mutation(
            &json!({"op":"accounts.delete", "id":original.id}),
            None,
            AppConfig::default(),
        )
        .unwrap();
        assert_eq!(deleted["warning"], "Account no longer exists");
        assert_eq!(deleted["config"]["accounts"], json!([]));

        // The supervisor can discover another writer after it accepts the mutation gate.
        let after_begin = transaction_reply(super::super::AccountTransactionJobResult {
            config,
            status: Some("Configuration changed. Reopen the editor.".into()),
            applied: false,
            refresh_passwords: false,
            recovery_pending: false,
            recovery_signal_confirmed: true,
            blocked_reason: None,
        });
        assert_eq!(
            after_begin["warning"],
            "Configuration changed. Reopen the editor."
        );
        assert_eq!(after_begin["config"]["accounts"], json!([updated]));
    }

    #[test]
    fn desktop_preparation_uses_the_rows_supplied_by_the_ui() {
        let mut account = Account::new("row@example.test");
        for linked in [false, true] {
            if linked {
                account.vm_target = "Visible VM".into();
                account.vm_device_id = "open-window".into();
            }
            let request = serde_json::to_vec(&json!({
                "op": "accounts.enter", "id": account.id, "accounts": [&account]
            }))
            .unwrap();
            let mut plan = std::ptr::null_mut();
            let mut edit = false;
            let error = unsafe {
                waal_prepare_desktop(request.as_ptr(), request.len(), &mut plan, &mut edit)
            };
            assert!(error.is_null(), "Valid account rows should resolve");
            // Consume any prepared target without opening Windows App in the test.
            let prepared = (!plan.is_null()).then(|| unsafe { Box::from_raw(plan) });
            assert_eq!(prepared.is_some(), linked);
            assert_eq!(edit, !linked);
        }
    }

    #[test]
    fn editor_imports_only_missing_invalid_and_gateway_addresses() {
        for (address, needed) in [
            ("", true),
            ("not a host", true),
            ("rdgateway-01.wvd.microsoft.com", true),
            ("Desk.test.", false),
            ("[2001:db8::1]", false),
        ] {
            assert_eq!(
                unsafe { waal_remote_pc_needs_lookup(address.as_ptr(), address.len()) },
                needed
            );
        }
    }

    #[test]
    fn editor_accepts_a_snapshot_of_an_account_that_fits_on_disk() {
        let mut account = Account::new("large@example.test");
        account.has_saved_password = true;
        account.vm_profile = "profile/".repeat(50_000);
        let saved = AppConfig {
            accounts: vec![account.clone()],
            ..Default::default()
        };
        let disk_size = serde_json::to_vec_pretty(&saved).unwrap().len();
        let bytes = serde_json::to_vec(&json!({
            "kind":"save", "accounts":saved.accounts, "account":account,
            "original":account, "passwordBytes":0,
        }))
        .unwrap();
        let disk_limit = crate::storage::MAX_CONFIG_FILE_BYTES as usize;
        assert!(disk_size <= disk_limit && bytes.len() > disk_limit);
        let error = unsafe { waal_validate_account_input(bytes.as_ptr(), bytes.len()) };
        if !error.is_null() {
            panic!("Editor rejected a loadable account: {:?}", unsafe {
                CString::from_raw(error)
            });
        }
    }

    #[test]
    fn native_recorder_uses_the_same_physical_keys_as_registration() {
        for key in 0..=127 {
            for modifiers in 0..=15 {
                let expected = crate::macos_shortcuts::shortcut_key_from_keycode(key)
                    .and_then(|letter| DesktopShortcut::new(modifiers, letter));
                assert_eq!(
                    waal_shortcut_key(key, modifiers),
                    expected.map_or(0, |s| s.key as u8)
                );
            }
        }
    }

    #[test]
    fn native_validation_checks_conflicts_before_taking_the_password() {
        let mut first = Account::new("first@example.test");
        first.has_saved_password = true;
        let mut draft = Account::new("FIRST@example.test");
        let mut input = json!({"kind":"save", "accounts":[first.clone()],
            "account":draft, "passwordBytes":12});
        let no_probe = |_| panic!("no shortcut assigned");
        assert_eq!(
            validate_input(&input, no_probe).unwrap_err().to_string(),
            "An enabled account with this email already exists"
        );
        draft.username = "second@example.test".into();
        input["account"] = json!(draft);
        assert!(validate_input(&input, no_probe).is_ok());
        input["passwordBytes"] = 0.into();
        assert_eq!(
            validate_input(&input, no_probe).unwrap_err().to_string(),
            "Password is required"
        );
        input["account"] = json!(first);
        input["original"] = json!(first);
        assert!(validate_input(&input, no_probe).is_ok());
        input["accounts"][0]["enabled"] = false.into();
        assert!(validate_input(&input, no_probe).is_ok());
        input["accounts"][0]["username"] = "changed@example.test".into();
        assert_eq!(
            validate_input(&input, no_probe).unwrap_err().to_string(),
            "This account changed. Reopen the editor."
        );
    }

    #[test]
    fn native_shortcut_feedback_probes_new_chords_on_the_ui_side() {
        let chord = DesktopShortcut::new(DesktopShortcut::CONTROL, '7').unwrap();
        let mut owner = Account::new("owner@example.test");
        owner.desktop_shortcut = Some(chord);
        owner.has_saved_password = true;
        let mut draft = Account::new("new@example.test");
        draft.desktop_shortcut = Some(chord);
        let mut input = json!({"kind":"shortcut", "account":draft, "accounts":[owner]});
        assert!(validate_input(&input, |_| panic!("duplicate before probe"))
            .unwrap_err()
            .to_string()
            .contains("already opens the desktop"));
        draft.desktop_shortcut = DesktopShortcut::new(DesktopShortcut::OPTION, '4');
        input["account"] = json!(draft);
        assert!(validate_input(&input, |_| bail!("reserved chord"))
            .unwrap_err()
            .to_string()
            .contains("reserved chord"));
        input["kind"] = "save".into();
        input["passwordBytes"] = 10.into();
        assert!(validate_input(&input, |candidate| {
            assert_eq!(Some(candidate), draft.desktop_shortcut);
            Ok(())
        })
        .is_ok());
        input["account"] = json!(owner);
        input["original"] = json!(owner);
        assert!(validate_input(&input, |_| panic!(
            "unchanged shortcuts need no new reservation"
        ))
        .is_ok());
    }
}
