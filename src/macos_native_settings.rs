//! Settings actions for the authorized AppKit full UI child.
use crate::telegram_notifications::{self, LinkState};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use uuid::Uuid;

static RECOVERY_CONFIRMATION_NEEDED: AtomicBool = AtomicBool::new(false);

pub(crate) fn require_recovery_confirmation(reply: &mut Value) {
    RECOVERY_CONFIRMATION_NEEDED.store(true, Ordering::Release);
    reply["retryRecoveryAfterSeconds"] =
        crate::app::STORAGE_RECOVERY_SIGNAL_RETRY_INTERVAL.as_secs_f64().into();
}

// Swift receives only a generation identifier. The pending start URL stays in Rust and can
// only be opened or cancelled if it still belongs to the generation the user selected.
static PENDING_LINK: Mutex<Option<(String, Uuid)>> = Mutex::new(None);

// Called by AppKit on the main thread after checking that the original page
// is still visible. A second queued network/Keychain call could outlive that page.
#[no_mangle]
unsafe extern "C" fn waal_open_pending_telegram(bytes: *const u8, length: usize) -> bool {
    if bytes.is_null() || length != 36 {
        return false;
    }
    let Ok(generation) =
        Uuid::try_parse_ascii(unsafe { std::slice::from_raw_parts(bytes, length) })
    else {
        return false;
    };
    let Ok(pending) = PENDING_LINK.lock() else {
        return false;
    };
    pending
        .as_ref()
        .is_some_and(|(url, id)| *id == generation && crate::ui::telegram::open_telegram(url))
}

fn telegram_state(state: LinkState) -> Result<Value> {
    let mut prior = PENDING_LINK
        .lock()
        .map_err(|_| anyhow!("Telegram status unavailable."))?;
    if let LinkState::Pending { url } = state {
        if prior.as_ref().is_none_or(|(previous, _)| previous != &url) {
            *prior = Some((url, Uuid::new_v4()));
        }
        let generation = prior.as_ref().unwrap().1.to_string();
        return Ok(json!({"state":"pending","generation":generation}));
    }
    *prior = None;
    let status = match state {
        LinkState::Linked => "linked",
        LinkState::Expired => "expired",
        LinkState::Unlinked => "unlinked",
        LinkState::Pending { .. } => unreachable!(),
    };
    Ok(json!({"state":status}))
}

fn pending_url(command: &Value) -> Result<Option<String>> {
    let generation = command["generation"]
        .as_str()
        .and_then(|raw| raw.parse::<Uuid>().ok())
        .context("Telegram link changed. Refresh and try again.")?;
    let prior = PENDING_LINK
        .lock()
        .map_err(|_| anyhow!("Telegram status unavailable."))?;
    Ok(prior
        .as_ref()
        .filter(|(_, g)| *g == generation)
        .map(|(url, _)| url.clone()))
}

pub(crate) fn handle(command: &Value) -> Result<Value> {
    match command["op"].as_str().unwrap_or_default() {
        "settings.confirmRecovery" => {
            if RECOVERY_CONFIRMATION_NEEDED.load(Ordering::Acquire) {
                crate::ui::settings::signal_storage_recovery_block(true)?;
                RECOVERY_CONFIRMATION_NEEDED.store(false, Ordering::Release);
            }
            Ok(json!({}))
        }
        "settings.read" => {
            let current =
                crate::read_full_ui_config().context("Could not read the saved settings.")?;
            let mut config = serde_json::to_value(current.config)?;
            config["_storageReady"] = current.storage_recovery_ready.into();
            Ok(json!({"config":config}))
        }
        "settings.set" => {
            crate::ui::accounts::native::ensure_mutations_ready()?;
            let current =
                crate::read_full_ui_config().context("Could not read the saved settings.")?;
            anyhow::ensure!(
                current.storage_recovery_ready,
                "Settings are unavailable until storage recovery completes."
            );
            let mut draft = current.config.settings.clone();
            let changes = command["values"]
                .as_object()
                .context("Missing settings changes.")?;
            for (key, value) in changes {
                let value = value.as_bool().context("Expected an on/off setting.")?;
                match key.as_str() {
                    "auto_start" => draft.auto_start = value,
                    "start_minimized" => draft.start_minimized = value,
                    "hide_menu_bar_icon" => draft.hide_menu_bar_icon = value,
                    "show_menu_diagnostics" => draft.show_menu_diagnostics = value,
                    "close_connection_center_after_connect" => {
                        draft.close_connection_center_after_connect = value
                    }
                    "require_password_prompt_focus" => draft.require_password_prompt_focus = value,
                    "mcp_codex_enabled" => draft.mcp_codex_enabled = value,
                    "mcp_cursor_enabled" => draft.mcp_cursor_enabled = value,
                    "mcp_claude_code_enabled" => draft.mcp_claude_code_enabled = value,
                    "mcp_t3_code_enabled" => draft.mcp_t3_code_enabled = value,
                    "mcp_hermes_enabled" => draft.mcp_hermes_enabled = value,
                    "use_keyring" => draft.use_keyring = value,
                    _ => bail!("Unknown AutoLogin setting."),
                }
            }
            if draft == current.config.settings {
                return Ok(json!({"config":current.config, "status":""}));
            }
            let (config, status, needs_confirmation) =
                crate::ui::settings::save_from_native(&current.config, draft);
            let mut response = json!({"config":config,"status":status});
            if needs_confirmation {
                require_recovery_confirmation(&mut response);
            }
            Ok(response)
        }
        "settings.mcpClients" => {
            let clients = crate::macos_mcp_clients::Provider::detected();
            let current = crate::read_full_ui_config()?;
            let warnings = if current.storage_recovery_ready {
                crate::macos_client_registration::sync(&current.config.settings, &clients, &clients)
            } else {
                Vec::new()
            };
            Ok(json!({
                "clients": clients.iter().map(|client| client.key()).collect::<Vec<_>>(),
                "status": warnings.join(" ")
            }))
        }
        "settings.phone" => Ok(crate::macos_native_phone::summary()),
        "settings.telegram.check" => {
            telegram_state(telegram_notifications::link_state().map_err(anyhow::Error::msg)?)
        }
        "settings.telegram.refresh" => {
            telegram_state(telegram_notifications::refresh_link().map_err(anyhow::Error::msg)?)
        }
        "settings.telegram.begin" => {
            telegram_state(telegram_notifications::begin_link().map_err(anyhow::Error::msg)?)
        }
        "settings.telegram.unlink" => {
            telegram_notifications::unlink().map_err(anyhow::Error::msg)?;
            telegram_state(LinkState::Unlinked)
        }
        "settings.telegram.cancel" => {
            let state = match pending_url(command)? {
                Some(expected) => telegram_notifications::cancel_pending(&expected),
                None => telegram_notifications::saved_link_state(),
            };
            telegram_state(state.map_err(anyhow::Error::msg)?)
        }
        _ => bail!("Unknown Settings action."),
    }
}
