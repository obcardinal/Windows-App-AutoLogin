#[cfg(target_os = "macos")]
#[path = "../macos_native_accounts.rs"]
pub(crate) mod native;
#[cfg(target_os = "macos")]
#[path = "remote_pc_import.rs"]
mod remote_pc_import;
#[cfg(target_os = "macos")]
mod shortcut_editor;
#[cfg(target_os = "macos")]
use crate::macos_ax::desktops::{DeviceChoice, DeviceChoices};
#[cfg(target_os = "macos")]
use remote_pc_import::RemotePcLookup;

use crate::app::{
    AutoLoginApp, BackgroundMutationExecutor, SettingsMutationGuard,
    CONFIG_MUTATION_RECOVERY_REASON,
};
#[cfg(target_os = "macos")]
use crate::models::{canonical_remote_pc, DesktopShortcut};
use crate::models::{Account, AccountId, AppConfig};
use crate::single_instance;
use crate::storage::{
    begin_account_config_save_journal_with_revision, begin_account_delete_journal,
    begin_account_enabled_toggle_journal, cleanup_unused_fallback_key_material,
    clear_pending_storage_operation, config_write_committed, delete_account,
    finish_account_password_write, is_pending_storage_operation_in_progress, load_password,
    load_password_for_rollback_verification, mark_account_config_rollback_journal,
    mark_account_delete_committed_journal, mark_account_enabled_toggle_committed_journal,
    new_account_config_revision_marker, new_account_config_rollback_marker,
    pending_storage_recovery_user_status, save_config,
    write_account_password_borrowed_for_rollback, write_account_password_borrowed_with_revision,
    write_account_password_owned_with_revision, PasswordWriteReceipt, StaleBackendCleanupWarning,
};
use crate::ui::theme;
use eframe::egui;
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::time::{Duration, Instant};
use zeroize::{Zeroize, Zeroizing};

const ACCOUNT_TOGGLE_BEGIN_FAILED_REASON: &str =
    "Account changes are unavailable because the monitor could not pause safely. Restart the app to try again.";
const ACCOUNT_TOGGLE_CANCEL_FAILED_REASON: &str =
    "Account changes are unavailable because the failed update could not be cancelled safely. Restart the app before changing accounts again.";
const ACCOUNT_TOGGLE_RELOAD_FAILED_REASON: &str =
    "Account changes are unavailable because the monitor could not confirm the current configuration. Restart the app before changing accounts again.";
const ACCOUNT_TOGGLE_JOB_DISCONNECTED_REASON: &str =
    "Account changes are unavailable because the background update did not finish safely. Restart the app before changing accounts again.";
const ACCOUNT_TRANSACTION_IN_PROGRESS_REASON: &str =
    "Wait for the current account or settings update to finish.";

const STATE_COLUMN_WIDTH: f32 = 56.0;
const ACCOUNT_EMAIL_FONT_SIZE: f32 = 14.0;
const TABLE_SPACING: f32 = 8.0;
const ACCOUNT_TILE_SIZE: f32 = 31.0;
const ACCOUNT_ROW_PADDING: i8 = 9;
const ACTIONS_COLUMN_WIDTH: f32 = ACCOUNT_TILE_SIZE * 4.0 + TABLE_SPACING * 3.0;
const FIXED_TABLE_WIDTH: f32 = STATE_COLUMN_WIDTH + ACTIONS_COLUMN_WIDTH + 2.0 * TABLE_SPACING;
const ADD_ACCOUNT_DIAMETER: f32 = 24.0;
const ACCOUNT_ROW_HEIGHT: f32 = ACCOUNT_TILE_SIZE + 2.0 * ACCOUNT_ROW_PADDING as f32;
const ACCOUNT_ROW_DIVIDER_HEIGHT: f32 = 1.0;
const MAX_VISIBLE_ACCOUNT_ROWS: usize = 5;
const ACCOUNT_EDITOR_WIDTH: f32 = 480.0;
const ACCOUNT_EDITOR_MARGIN: i8 = theme::WINDOW_MARGIN;
const ACCOUNT_EDITOR_LABEL_WIDTH: f32 = 100.0;
const ACCOUNT_EDITOR_SPACING: i8 = 8;
#[cfg(test)]
const ACCOUNT_EDITOR_FIELD_WIDTH: f32 = 332.0;
const ACCOUNT_EDITOR_CONTROL_HEIGHT: f32 = 28.0;
#[cfg(target_os = "macos")]
const ACCOUNT_EDITOR_LABEL_ICON_GAP: f32 = 4.0;
const ACCOUNT_EDITOR_TOGGLE_WIDTH: f32 = 38.0;
#[cfg(target_os = "macos")]
const ACCOUNT_2FA_HELP: &str =
    "AutoLogin enters the Microsoft Authenticator number on your iPhone over Wi-Fi.";
#[cfg(target_os = "macos")]
const RECONNECT_HELP: &str =
    "AutoLogin closes and reopens the VM when it detects the Windows password screen.";
#[cfg(target_os = "macos")]
const VM_MOUSE_HELP: &str =
    "Monitor moves the pointer in this VM every 4 minutes without switching windows.";
#[cfg(target_os = "macos")]
const SCREEN_RECORDING_PERMISSION_CACHE: &str = "locked_vm_screen_recording_permission";
const ACTION_ICON_SIZE: f32 = 16.0;
const PASSWORD_ICON_SIZE: f32 = 18.0;
const PASSWORD_EDITOR_ID_SALT: &str = "account_password_editor";
pub(crate) const PASSWORD_EDITOR_MAX_BYTES: usize = 4096;
const ACCOUNT_TOGGLE_BURST_QUIET_PERIOD: Duration = Duration::from_millis(75);
const ACCOUNT_TOGGLE_BURST_MAX_COALESCE_PERIOD: Duration = Duration::from_millis(250);
const ACCOUNT_TOGGLE_START_RETRY_DELAY: Duration = Duration::from_secs(1);
const ACCOUNT_TOGGLE_INTENT_QUEUE_CAPACITY: usize = 16;
const OPEN_DESKTOP_ICON: &[u8] = include_bytes!("../../assets/icons/open-desktop.svg");
const COPY_EMAIL_ICON: &[u8] = include_bytes!("../../assets/icons/copy.svg");
const CHECK_ICON: &[u8] = include_bytes!("../../assets/icons/check.svg");
const PENCIL_ICON: &[u8] = include_bytes!("../../assets/icons/pencil.svg");
const REMOVE_ACCOUNT_ICON: &[u8] = include_bytes!("../../assets/icons/x.svg");
const EYE_ICON: &[u8] = include_bytes!("../../assets/icons/eye.svg");
const EYE_OFF_ICON: &[u8] = include_bytes!("../../assets/icons/eye-off.svg");

pub(crate) fn visible_account_rows_height(count: usize) -> f32 {
    let rows = count.min(MAX_VISIBLE_ACCOUNT_ROWS);
    rows as f32 * ACCOUNT_ROW_HEIGHT + rows.saturating_sub(1) as f32 * ACCOUNT_ROW_DIVIDER_HEIGHT
}

pub fn show(ui: &mut egui::Ui, app: &mut AutoLoginApp) -> f32 {
    let content_top = ui.cursor().top();
    let mut clipped_rows_height = 0.0;
    let mut row_actions = AccountRowActions::default();
    let mut account_to_delete: Option<AccountId> = None;
    let modal_open = app.editing_account.is_some() || app.confirm_delete_account.is_some();
    let availability = account_control_availability(app);
    let device_launch_busy = poll_device_launch(ui.ctx(), app);
    let toggle_controls_enabled = !modal_open && availability.toggle_controls_ready;
    let launch_controls_enabled = !modal_open && availability.launch_controls_ready;
    let projected_enabled_states = projected_account_enabled_states(app);
    let row_controls = AccountRowControls {
        toggle: toggle_controls_enabled,
        enter: !modal_open && !device_launch_busy,
        edit: launch_controls_enabled,
        delete: launch_controls_enabled,
        edit_disabled_reason: launch_controls_disabled_reason(&availability),
    };

    let adding_account = app
        .editing_account
        .as_ref()
        .is_some_and(|draft| !app.config.accounts.iter().any(|saved| saved.id == draft.id));
    let can_add = launch_controls_enabled || adding_account;
    let mut card = theme::compact_frame();
    if !app.config.accounts.is_empty() {
        card.inner_margin = egui::Margin {
            top: ACCOUNT_ROW_PADDING,
            ..egui::Margin::symmetric(ACCOUNT_ROW_PADDING, 0)
        };
    }
    let add_account = card
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if app.config.accounts.is_empty() {
                return ui
                    .vertical_centered(|ui| {
                        ui.add_space(18.0);
                        let (tile, _) =
                            ui.allocate_exact_size(egui::vec2(42.0, 42.0), egui::Sense::hover());
                        ui.painter().rect_filled(tile, 12, theme::ACCENT_SOFT);
                        egui::Image::new(egui::include_image!("../../assets/icons/users.svg"))
                            .tint(theme::ACCENT)
                            .paint_at(ui, tile.shrink(10.0));
                        ui.label(
                            egui::RichText::new("No accounts yet")
                                .size(17.0)
                                .line_height(Some(21.0))
                                .strong()
                                .color(theme::TEXT),
                        );
                        ui.add_space(4.0);
                        let add = ui.add_enabled(can_add, theme::primary_button("Add Account"));
                        ui.add_space(18.0);
                        add
                    })
                    .inner;
            }
            let count = app.config.accounts.len();
            let desired_rows_height = visible_account_rows_height(count);
            ui.spacing_mut().item_spacing = egui::vec2(TABLE_SPACING, 0.0);
            let add = show_accounts_header(ui, can_add);

            ui.visuals_mut().clip_rect_margin = 0.0;
            let rows = egui::ScrollArea::vertical()
                .id_salt("account_rows")
                .max_height(desired_rows_height)
                .min_scrolled_height(0.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for (idx, account) in app.config.accounts.iter().enumerate() {
                        let displayed_enabled = projected_enabled_states
                            .get(&account.id)
                            .copied()
                            .unwrap_or(account.enabled);
                        ui.push_id(&account.id, |ui| {
                            show_account_row(
                                ui,
                                account,
                                displayed_enabled,
                                AccountRowControls {
                                    edit: row_controls.edit
                                        || app
                                            .editing_account
                                            .as_ref()
                                            .is_some_and(|draft| draft.id == account.id),
                                    ..row_controls
                                },
                                &mut row_actions,
                            );
                        });
                        if idx + 1 < count {
                            ui.scope(|ui| {
                                ui.multiply_opacity(0.45);
                                ui.add(
                                    egui::Separator::default().spacing(ACCOUNT_ROW_DIVIDER_HEIGHT),
                                );
                            });
                        }
                    }
                });
            // A short window clips the table on this pass. Its ideal height
            // still includes every row up to the cap so the window can grow.
            clipped_rows_height = (desired_rows_height - rows.inner_rect.height()).max(0.0);
            add
        })
        .inner;
    if with_transaction_disabled_reason(add_account, launch_controls_disabled_reason(&availability))
        .clicked()
    {
        open_account_editor(ui.ctx(), app, Account::new(""));
    }

    if !availability.toggle_controls_ready {
        ui.add_space(8.0);
        if let Some(reason) = app.config_mutations_disabled_reason() {
            ui.label(theme::muted(reason));
        }
    }

    let content_height =
        ui.cursor().top() - ui.spacing().item_spacing.y - content_top + clipped_rows_height;

    if let Some(account) = row_actions.edit_account.take() {
        open_account_editor(ui.ctx(), app, account);
    }

    if let Some(id) = row_actions.enter_account.take() {
        enter_account(ui.ctx(), app, &id);
    }

    if let Some(account_id) = row_actions.confirm_delete_account.take() {
        app.confirm_delete_account = Some(account_id);
    }

    for (account_id, enabling) in std::mem::take(&mut row_actions.toggle_enabled) {
        match unique_account_index(&app.config.accounts, &account_id) {
            Ok(Some(index)) => {
                if let Some(error) = eager_account_toggle_validation_error(
                    app,
                    &app.config.accounts[index],
                    enabling,
                ) {
                    app.set_status(error);
                } else {
                    request_background_account_toggle(app, ui.ctx(), account_id, enabling);
                }
            }
            Ok(None) => (),
            Err(message) => app.set_status(message),
        }
    }

    show_delete_confirmation(ui, app, &mut account_to_delete);

    if let Some(account_id) = account_to_delete {
        request_background_account_delete(app, ui.ctx(), account_id);
        app.confirm_delete_account = None;
    }

    content_height
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AccountControlAvailability {
    toggle_controls_ready: bool,
    launch_controls_ready: bool,
    transaction_controls_ready: bool,
    transaction_disabled_reason: Option<String>,
}

fn account_control_availability(app: &AutoLoginApp) -> AccountControlAvailability {
    let toggle_controls_ready = app.account_mutations_ready();
    // Presentation and final Save/Delete clicks remain responsive while a
    // checkbox save owns the durable mutation lease. Durable work is
    // serialized by the shared background FIFO, not by disabling controls.
    let launch_controls_ready = toggle_controls_ready;
    let transaction_controls_ready = app.account_transaction_ready();
    let transaction_disabled_reason = if transaction_controls_ready {
        None
    } else {
        Some(
            app.config_mutations_disabled_reason()
                .unwrap_or(ACCOUNT_TRANSACTION_IN_PROGRESS_REASON)
                .to_string(),
        )
    };
    AccountControlAvailability {
        toggle_controls_ready,
        launch_controls_ready,
        transaction_controls_ready,
        transaction_disabled_reason,
    }
}

fn launch_controls_disabled_reason(availability: &AccountControlAvailability) -> Option<&str> {
    (!availability.launch_controls_ready)
        .then_some(availability.transaction_disabled_reason.as_deref())
        .flatten()
}

fn with_transaction_disabled_reason(
    response: egui::Response,
    disabled_reason: Option<&str>,
) -> egui::Response {
    match disabled_reason {
        Some(reason) => response.on_disabled_hover_text(reason),
        None => response,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AccountToggleIntent {
    sequence: u64,
    account_id: AccountId,
    enabled: bool,
}

impl AccountToggleIntent {
    fn needs_processing(&self, accounts: &[Account]) -> bool {
        match unique_account_index(accounts, &self.account_id) {
            Ok(Some(index)) => accounts[index].enabled != self.enabled,
            Ok(None) => false,
            // Let the batch report an invalid identity at this click's position.
            Err(_) => true,
        }
    }

    fn pending_after_failure(&self, accounts: &[Account]) -> bool {
        accounts
            .iter()
            .find(|row| row.id == self.account_id)
            .is_some_and(|row| row.enabled != self.enabled)
    }
}

pub(crate) struct PendingAccountToggle {
    receiver: Receiver<AccountToggleCompletion>,
    intent_sender: SyncSender<AccountToggleIntent>,
    base_config: AppConfig,
    displayed_intents: Vec<AccountToggleIntent>,
    deferred_local_sync_required: bool,
    deferred_refresh_passwords_required: bool,
}

pub(crate) enum AccountTransactionIntent {
    Save {
        sequence: u64,
        account: Account,
        original: Option<Box<Account>>,
        password: Option<Zeroizing<String>>,
    },
    Delete {
        sequence: u64,
        account_id: AccountId,
    },
}

impl AccountTransactionIntent {
    fn sequence(&self) -> u64 {
        match self {
            Self::Save { sequence, .. } | Self::Delete { sequence, .. } => *sequence,
        }
    }
}

pub(crate) struct PendingAccountTransaction {
    receiver: Receiver<AccountTransactionCompletion>,
    base_config: AppConfig,
    deferred_local_sync_required: bool,
    deferred_refresh_passwords_required: bool,
}

#[cfg(test)]
impl PendingAccountTransaction {
    pub(crate) fn inert_for_test(base_config: AppConfig) -> Self {
        let (sender, receiver) = mpsc::sync_channel(1);
        std::mem::forget(sender);
        Self {
            receiver,
            base_config,
            deferred_local_sync_required: false,
            deferred_refresh_passwords_required: false,
        }
    }
}

enum AccountTransactionCompletion {
    BeginFailed { status: String },
    Finished(AccountTransactionJobResult),
}

struct AccountTransactionJobResult {
    config: AppConfig,
    status: Option<String>,
    applied: bool,
    refresh_passwords: bool,
    recovery_pending: bool,
    recovery_signal_confirmed: bool,
    blocked_reason: Option<String>,
}

struct AccountTransactionResult {
    config: AppConfig,
    status: Option<String>,
    applied: bool,
    refresh_passwords: bool,
    recovery_pending: bool,
}

impl PendingAccountToggle {
    fn displayed_enabled(&self, account: &Account) -> Option<(u64, bool)> {
        latest_account_toggle_intent(&self.displayed_intents, &account.id)
            .map(|intent| (intent.sequence, intent.enabled))
    }

    fn record_intent(&mut self, intent: AccountToggleIntent) {
        record_latest_account_toggle_intent(&mut self.displayed_intents, intent.clone());
        // An unbounded std channel send only copies the small non-secret
        // intent into memory. If the worker has just finalized, keeping the
        // intent in displayed_intents lets the owner start a successor after
        // it receives the completion.
        // Never wait on the channel's internal mutex from an egui callback.
        // If a burst fills this bounded queue, displayed_intents still retains
        // the newest value and completion starts one authoritative successor.
        let _ = self.intent_sender.try_send(intent);
    }

    #[cfg(test)]
    pub(crate) fn inert_for_test(base_config: AppConfig) -> Self {
        let (sender, receiver) = mpsc::sync_channel(1);
        std::mem::forget(sender);
        let (intent_sender, intent_receiver) = mpsc::sync_channel(1);
        std::mem::forget(intent_receiver);
        let displayed_intents = base_config
            .accounts
            .first()
            .map(|account| AccountToggleIntent {
                sequence: 1,
                account_id: account.id.clone(),
                enabled: !account.enabled,
            })
            .into_iter()
            .collect();
        Self {
            receiver,
            intent_sender,
            base_config,
            displayed_intents,
            deferred_local_sync_required: false,
            deferred_refresh_passwords_required: false,
        }
    }
}

enum AccountToggleCompletion {
    BeginFailed { status: String },
    Finished(AccountToggleJobResult),
}

struct AccountToggleJobResult {
    config: AppConfig,
    status: Option<String>,
    applied: bool,
    failed_intent: Option<AccountToggleIntent>,
    recovery_pending: bool,
    recovery_signal_confirmed: bool,
    blocked_reason: Option<String>,
}

#[derive(Debug)]
struct AccountToggleBatchResult {
    config: AppConfig,
    status: Option<String>,
    applied: bool,
    failed_intent: Option<AccountToggleIntent>,
    config_durability_warning: bool,
    journal_cleanup_warning: bool,
}

fn latest_account_toggle_intent<'a>(
    intents: &'a [AccountToggleIntent],
    account_id: &str,
) -> Option<&'a AccountToggleIntent> {
    intents
        .iter()
        .filter(|intent| intent.account_id == account_id)
        .max_by_key(|intent| intent.sequence)
}

fn record_latest_account_toggle_intent(
    intents: &mut Vec<AccountToggleIntent>,
    intent: AccountToggleIntent,
) {
    intents.retain(|existing| existing.account_id != intent.account_id);
    intents.push(intent);
}

fn record_queued_account_toggle_intent(app: &mut AutoLoginApp, intent: AccountToggleIntent) {
    // Save/Delete intents are ordering barriers. Coalesce only with toggles in
    // the same segment after the most recent barrier; otherwise
    // OFF -> Save -> ON could incorrectly erase the OFF that Save must observe.
    let segment_start = app
        .queued_account_transactions
        .iter()
        .map(AccountTransactionIntent::sequence)
        .filter(|sequence| *sequence < intent.sequence)
        .max()
        .unwrap_or(0);
    app.queued_account_toggles.retain(|existing| {
        existing.account_id != intent.account_id || existing.sequence <= segment_start
    });
    app.queued_account_toggles.push(intent);
}

fn projected_account_enabled(app: &AutoLoginApp, account: &Account) -> bool {
    let active = app
        .pending_account_toggle
        .as_ref()
        .and_then(|pending| pending.displayed_enabled(account));
    let queued = latest_account_toggle_intent(&app.queued_account_toggles, &account.id)
        .map(|intent| (intent.sequence, intent.enabled));
    match (active, queued) {
        (Some(active), Some(queued)) => {
            if active.0 >= queued.0 {
                active.1
            } else {
                queued.1
            }
        }
        (Some(active), None) => active.1,
        (None, Some(queued)) => queued.1,
        (None, None) => account.enabled,
    }
}

fn projected_account_enabled_states(app: &AutoLoginApp) -> HashMap<AccountId, bool> {
    // Only pending changes override a row. Legacy rows can share an ID and
    // still have different saved states.
    let mut latest_intents: HashMap<&str, (u64, bool)> = HashMap::new();
    let active_intents = app
        .pending_account_toggle
        .as_ref()
        .into_iter()
        .flat_map(|pending| pending.displayed_intents.iter());
    for intent in active_intents.chain(app.queued_account_toggles.iter()) {
        let latest = latest_intents
            .entry(intent.account_id.as_str())
            .or_insert((intent.sequence, intent.enabled));
        if intent.sequence >= latest.0 {
            *latest = (intent.sequence, intent.enabled);
        }
    }
    latest_intents
        .into_iter()
        .map(|(account_id, (_, enabled))| (account_id.to_owned(), enabled))
        .collect()
}

fn projected_enabled_email_conflict(
    app: &AutoLoginApp,
    account_id: &str,
    candidate_email: &str,
) -> bool {
    app.config.accounts.iter().any(|other| {
        other.id != account_id
            && projected_account_enabled(app, other)
            && other
                .username
                .trim()
                .eq_ignore_ascii_case(candidate_email.trim())
    })
}

fn eager_account_toggle_validation_error(
    app: &AutoLoginApp,
    account: &Account,
    enabling: bool,
) -> Option<&'static str> {
    if !enabling {
        return None;
    }
    // A preceding queued Save/Delete may change email/password metadata before
    // this toggle reaches the FIFO head. Accept the click now; the worker
    // validates against the authoritative post-predecessor configuration.
    if app.pending_account_transaction.is_some() || !app.queued_account_transactions.is_empty() {
        return None;
    }
    if account.username.trim().is_empty() {
        return Some("Email is required");
    }
    if !account.has_saved_password {
        return Some("Password is required before enabling this account");
    }
    if projected_enabled_email_conflict(app, &account.id, account.username.trim()) {
        return Some("An enabled account with this email already exists");
    }
    None
}

fn validate_authoritative_account_toggle(
    config: &AppConfig,
    account: &Account,
    enabling: bool,
) -> Result<(), String> {
    if !enabling {
        return Ok(());
    }
    if account.username.trim().is_empty() {
        return Err("Email is required".to_string());
    }
    if !account.has_saved_password {
        return Err("Password is required before enabling this account".to_string());
    }
    if config.accounts.iter().any(|other| {
        other.id != account.id && enabled_account_conflicts_with_candidate(other, &account.username)
    }) {
        return Err("An enabled account with this email already exists".to_string());
    }
    Ok(())
}

fn next_account_toggle_sequence(app: &mut AutoLoginApp) -> u64 {
    app.next_account_toggle_intent_sequence =
        app.next_account_toggle_intent_sequence.wrapping_add(1);
    if app.next_account_toggle_intent_sequence == 0 {
        app.next_account_toggle_intent_sequence = 1;
    }
    app.next_account_toggle_intent_sequence
}

fn request_background_account_toggle(
    app: &mut AutoLoginApp,
    ctx: &egui::Context,
    account_id: AccountId,
    enabled: bool,
) {
    let intent = AccountToggleIntent {
        sequence: next_account_toggle_sequence(app),
        account_id,
        enabled,
    };
    if app.account_toggle_failure_status_sequence.take().is_some() {
        app.status_message = None;
    }
    if app.pending_account_toggle.is_some() {
        let transaction_precedes_intent = app
            .queued_account_transactions
            .front()
            .is_some_and(|transaction| transaction.sequence() < intent.sequence);
        if transaction_precedes_intent {
            record_queued_account_toggle_intent(app, intent);
        } else {
            app.pending_account_toggle
                .as_mut()
                .expect("the active toggle must still be pending")
                .record_intent(intent);
        }
        ctx.request_repaint();
        return;
    }

    // A fresh user action may retry immediately after a transient executor
    // submission failure; automatic retries remain throttled below.
    app.account_toggle_start_retry_at = None;
    record_queued_account_toggle_intent(app, intent);
    // Schedule the optimistic repaint before preparing the owned background
    // job. Everything below is allocation-only plus a bounded `try_send`.
    ctx.request_repaint();
    let _ = start_queued_background_account_work(app, ctx, false, false);
}

fn request_background_account_delete(
    app: &mut AutoLoginApp,
    ctx: &egui::Context,
    account_id: AccountId,
) {
    if !app.account_transaction_ready() {
        return;
    }
    let sequence = next_account_toggle_sequence(app);
    app.queued_account_transactions
        .push_back(AccountTransactionIntent::Delete {
            sequence,
            account_id,
        });
    ctx.request_repaint();
    let _ = start_queued_background_account_work(app, ctx, false, false);
}

fn first_queued_toggle_sequence(app: &AutoLoginApp) -> Option<u64> {
    app.queued_account_toggles
        .iter()
        .map(|intent| intent.sequence)
        .min()
}

pub(crate) fn start_queued_background_account_work(
    app: &mut AutoLoginApp,
    ctx: &egui::Context,
    deferred_local_sync_required: bool,
    deferred_refresh_passwords_required: bool,
) -> bool {
    let toggle_sequence = first_queued_toggle_sequence(app);
    let transaction_sequence = app
        .queued_account_transactions
        .front()
        .map(AccountTransactionIntent::sequence);
    match (toggle_sequence, transaction_sequence) {
        (Some(toggle), Some(transaction)) if transaction < toggle => {
            start_queued_background_account_transaction(
                app,
                ctx,
                deferred_local_sync_required,
                deferred_refresh_passwords_required,
            )
        }
        (Some(_), _) => start_queued_background_account_toggle(
            app,
            ctx,
            deferred_local_sync_required,
            deferred_refresh_passwords_required,
        ),
        (None, Some(_)) => start_queued_background_account_transaction(
            app,
            ctx,
            deferred_local_sync_required,
            deferred_refresh_passwords_required,
        ),
        (None, None) => false,
    }
}

pub(crate) fn start_queued_background_account_toggle(
    app: &mut AutoLoginApp,
    ctx: &egui::Context,
    deferred_local_sync_required: bool,
    deferred_refresh_passwords_required: bool,
) -> bool {
    let executor = app.background_mutation_executor();
    start_queued_background_account_toggle_with_spawner(
        app,
        ctx,
        deferred_local_sync_required,
        deferred_refresh_passwords_required,
        move |job, repaint| match executor {
            Ok(executor) => submit_account_toggle_worker(executor, job, repaint),
            Err(error) => Err(error),
        },
    )
}

fn start_queued_background_account_toggle_with_spawner<S>(
    app: &mut AutoLoginApp,
    ctx: &egui::Context,
    deferred_local_sync_required: bool,
    deferred_refresh_passwords_required: bool,
    spawn_worker: S,
) -> bool
where
    S: FnOnce(
        Box<dyn FnOnce() -> AccountToggleCompletion + Send>,
        egui::Context,
    ) -> std::io::Result<Receiver<AccountToggleCompletion>>,
{
    if app.pending_account_toggle.is_some()
        || app.pending_account_transaction.is_some()
        || app.pending_settings_save.is_some()
        || app.settings_save_fail_closed_reason().is_some()
    {
        return false;
    }

    if let Some(retry_at) = app.account_toggle_start_retry_at {
        let now = Instant::now();
        if retry_at > now {
            ctx.request_repaint_after(retry_at.saturating_duration_since(now));
            return false;
        }
        app.account_toggle_start_retry_at = None;
    }

    app.queued_account_toggles
        .retain(|intent| intent.needs_processing(&app.config.accounts));
    if app.queued_account_toggles.is_empty() {
        if app.account_toggle_failure_status_sequence.take().is_some() {
            app.status_message = None;
        }
        return false;
    }

    if app
        .queued_account_transactions
        .front()
        .is_some_and(|intent| {
            first_queued_toggle_sequence(app).is_some_and(|sequence| intent.sequence() < sequence)
        })
    {
        return false;
    }

    let transaction_cutoff = app
        .queued_account_transactions
        .front()
        .map(AccountTransactionIntent::sequence);
    let mut initial_intents = Vec::new();
    for intent in std::mem::take(&mut app.queued_account_toggles) {
        if transaction_cutoff.is_none_or(|cutoff| intent.sequence < cutoff) {
            initial_intents.push(intent);
        } else {
            record_queued_account_toggle_intent(app, intent);
        }
    }
    let Some(settings_mutation) = app.reserve_background_settings_mutation() else {
        defer_account_toggle_start_retry(app, ctx, initial_intents);
        return false;
    };
    let mutation_begin = app.prepare_background_settings_mutation_begin();

    let base_config = app.config.clone();
    let batch_base_config = base_config.clone();
    let settings_window_mode = app.settings_window_mode();
    let worker_initial_intents = initial_intents.clone();
    let (intent_sender, intent_receiver) = mpsc::sync_channel(ACCOUNT_TOGGLE_INTENT_QUEUE_CAPACITY);
    let repaint = ctx.clone();
    let receiver = match spawn_worker(
        Box::new(move || {
            run_account_toggle_job(
                settings_mutation,
                settings_window_mode,
                move || mutation_begin.wait_for_quiescence(),
                single_instance::request_config_reload,
                || {
                    matches!(
                        crate::storage::pending_storage_recovery_is_clear(),
                        Ok(true)
                    ) && matches!(crate::storage::storage_recovery_block_is_clear(), Ok(true))
                },
                move || {
                    run_account_toggle_batch(
                        batch_base_config,
                        worker_initial_intents,
                        intent_receiver,
                        ACCOUNT_TOGGLE_BURST_QUIET_PERIOD,
                        ACCOUNT_TOGGLE_BURST_MAX_COALESCE_PERIOD,
                        |config, idx, intent| {
                            let account = &config.accounts[idx];
                            validate_authoritative_account_toggle(config, account, intent.enabled)?;
                            toggle_account_transaction(
                                config,
                                idx,
                                intent.enabled,
                                begin_account_enabled_toggle_journal,
                                mark_account_enabled_toggle_committed_journal,
                                save_config,
                                clear_pending_storage_operation,
                            )
                        },
                    )
                },
                move || signal_account_toggle_recovery_block(settings_window_mode),
            )
        }),
        repaint,
    ) {
        Ok(receiver) => receiver,
        Err(error) => {
            tracing::warn!(%error, "Could not submit the background account update");
            app.queued_account_toggles.clear();
            app.queued_account_transactions.clear();
            app.account_toggle_start_retry_at = None;
            app.account_toggle_failure_status_sequence = None;
            app.status_message = None;
            app.reject_background_mutation_submission(
                deferred_local_sync_required,
                deferred_refresh_passwords_required,
            );
            ctx.request_repaint();
            return false;
        }
    };

    // Keep the durable configuration authoritative while the worker runs.
    // Only rendering uses the requested value, so a failed transaction can
    // revert visually without ever exposing an uncommitted config to workers.
    if app.account_toggle_failure_status_sequence.take().is_some() {
        app.status_message = None;
    }
    app.pending_account_toggle = Some(PendingAccountToggle {
        receiver,
        intent_sender,
        base_config,
        displayed_intents: initial_intents,
        deferred_local_sync_required,
        deferred_refresh_passwords_required,
    });
    app.keep_window_open_for_pending_settings_save(ctx);
    ctx.request_repaint();
    true
}

fn defer_account_toggle_start_retry(
    app: &mut AutoLoginApp,
    ctx: &egui::Context,
    intents: Vec<AccountToggleIntent>,
) {
    for intent in intents {
        record_queued_account_toggle_intent(app, intent);
    }
    app.account_toggle_start_retry_at = Some(Instant::now() + ACCOUNT_TOGGLE_START_RETRY_DELAY);
    ctx.request_repaint_after(ACCOUNT_TOGGLE_START_RETRY_DELAY);
}

fn submit_account_toggle_worker<J>(
    executor: BackgroundMutationExecutor,
    job: J,
    repaint: egui::Context,
) -> std::io::Result<Receiver<AccountToggleCompletion>>
where
    J: FnOnce() -> AccountToggleCompletion + Send + 'static,
{
    let (sender, receiver) = mpsc::sync_channel(1);
    executor.try_submit(move || {
        let completion = job();
        let _ = sender.send(completion);
        repaint.request_repaint();
    })?;
    Ok(receiver)
}

#[allow(clippy::too_many_arguments)]
fn run_account_toggle_job<B, R, V, T, S>(
    mut settings_mutation: SettingsMutationGuard,
    settings_window_mode: bool,
    begin: B,
    reload: R,
    verify_storage_recovery_clear: V,
    transaction: T,
    signal_recovery_block: S,
) -> AccountToggleCompletion
where
    B: FnOnce() -> anyhow::Result<()>,
    R: FnOnce() -> anyhow::Result<()>,
    V: FnOnce() -> bool,
    T: FnOnce() -> AccountToggleBatchResult,
    S: FnOnce() -> anyhow::Result<()>,
{
    if let Err(error) = begin() {
        tracing::warn!(%error, "The background account update could not establish monitor quiescence");
        settings_mutation.finish_unacknowledged_begin();
        return AccountToggleCompletion::BeginFailed {
            status: format!(
                "The monitor could not pause safely before updating the account: {error}. Restart the app before trying again."
            ),
        };
    }
    settings_mutation.mark_begin_acknowledged();

    // A panic, lost result, ambiguous journal error, or failed durability
    // check after this boundary must never resume a stale supervisor config.
    // Only the explicit verified-clean rejection branch below may cancel.
    settings_mutation.mark_fail_closed();
    let transaction_result = transaction();
    let transaction_requires_recovery =
        transaction_result.config_durability_warning || transaction_result.journal_cleanup_warning;
    let recovery_pending = transaction_requires_recovery || !verify_storage_recovery_clear();

    if transaction_result.config_durability_warning {
        tracing::warn!("Account toggle committed, but config durability confirmation failed");
    } else if transaction_result.journal_cleanup_warning {
        tracing::warn!("Account toggle committed, but its recovery journal could not be cleared");
    }
    let AccountToggleBatchResult {
        config,
        mut status,
        applied,
        failed_intent,
        ..
    } = transaction_result;

    if !applied && !recovery_pending {
        let blocked_reason = settings_mutation
            .cancel_verified_abort()
            .err()
            .map(|error| {
                tracing::warn!(%error, "The rejected background account update could not be cancelled safely");
                ACCOUNT_TOGGLE_CANCEL_FAILED_REASON.to_string()
            });
        return AccountToggleCompletion::Finished(AccountToggleJobResult {
            config,
            status,
            applied,
            failed_intent,
            recovery_pending,
            recovery_signal_confirmed: true,
            blocked_reason,
        });
    }

    settings_mutation.mark_commit_started();
    let mut recovery_signal_confirmed = true;
    let blocked_reason = if recovery_pending {
        if let Err(error) = signal_recovery_block() {
            tracing::warn!(%error, "The background account update could not confirm the recovery block to every owner");
            recovery_signal_confirmed = false;
        }
        Some(CONFIG_MUTATION_RECOVERY_REASON.to_string())
    } else if settings_window_mode && applied {
        reload().err().map(|error| {
            tracing::warn!(%error, "The background account update committed, but supervisor reload acknowledgement failed");
            status = Some(format!(
                "The supervisor could not reload the saved account change: {error}"
            ));
            ACCOUNT_TOGGLE_RELOAD_FAILED_REASON.to_string()
        })
    } else {
        None
    };

    AccountToggleCompletion::Finished(AccountToggleJobResult {
        config,
        status,
        applied,
        failed_intent,
        recovery_pending,
        recovery_signal_confirmed,
        blocked_reason,
    })
}

fn signal_account_toggle_recovery_block(settings_window_mode: bool) -> anyhow::Result<()> {
    let persist_result = crate::storage::mark_storage_recovery_blocked();
    let signal_result = if settings_window_mode {
        single_instance::request_monitor_command(
            crate::single_instance::MonitorControlCommand::StorageRecoveryBlocked,
        )
    } else {
        Ok(())
    };
    persist_result.and(signal_result)
}

pub(crate) fn poll_background_account_toggle(app: &mut AutoLoginApp, ctx: &egui::Context) {
    if app.pending_account_toggle.is_none() {
        if app.pending_account_transaction.is_none() {
            let _ = start_queued_background_account_work(app, ctx, false, false);
        }
        return;
    }
    poll_background_account_toggle_with(
        app,
        ctx,
        crate::ui::settings::start_queued_background_save_after_account_toggle,
        start_queued_background_account_work,
        AutoLoginApp::start_background_storage_recovery_signal,
    );
}

fn poll_background_account_toggle_with<S, A, B>(
    app: &mut AutoLoginApp,
    ctx: &egui::Context,
    mut start_follow_up: S,
    mut start_account_successor: A,
    mut begin_recovery_block: B,
) where
    S: FnMut(&mut AutoLoginApp, &egui::Context, bool, bool) -> bool,
    A: FnMut(&mut AutoLoginApp, &egui::Context, bool, bool) -> bool,
    B: FnMut(&mut AutoLoginApp, &egui::Context),
{
    let completion = match app
        .pending_account_toggle
        .as_ref()
        .map(|pending| pending.receiver.try_recv())
    {
        None => return,
        Some(Err(TryRecvError::Empty)) => {
            ctx.request_repaint_after(Duration::from_millis(25));
            return;
        }
        Some(Err(TryRecvError::Disconnected)) => None,
        Some(Ok(completion)) => Some(completion),
    };
    let pending = app
        .pending_account_toggle
        .take()
        .expect("a completed account update must still be pending");

    let Some(completion) = completion else {
        app.set_status(
            "The background account update did not finish safely. Restart the app before changing accounts again.",
        );
        app.set_settings_changes_blocked_reason(Some(
            ACCOUNT_TOGGLE_JOB_DISCONNECTED_REASON.to_string(),
        ));
        app.queued_account_toggles.clear();
        app.queued_account_transactions.clear();
        begin_recovery_block(app, ctx);
        return;
    };

    if app.config != pending.base_config {
        app.set_status(
            "The account configuration changed while its background update was running. Restart the app before changing accounts again.",
        );
        app.set_settings_changes_blocked_reason(Some(
            ACCOUNT_TOGGLE_JOB_DISCONNECTED_REASON.to_string(),
        ));
        app.queued_account_toggles.clear();
        app.queued_account_transactions.clear();
        begin_recovery_block(app, ctx);
        return;
    }

    match completion {
        AccountToggleCompletion::BeginFailed { status } => {
            app.queued_account_toggles.clear();
            app.queued_account_transactions.clear();
            app.set_status(status);
            app.set_settings_changes_blocked_reason(Some(
                ACCOUNT_TOGGLE_BEGIN_FAILED_REASON.to_string(),
            ));
        }
        AccountToggleCompletion::Finished(result) => {
            let failed_sequence = result.failed_intent.as_ref().map(|intent| intent.sequence);
            let displayed_intents = pending.displayed_intents;
            let failed_status_is_superseded = result.failed_intent.as_ref().is_some_and(|failed| {
                displayed_intents.iter().any(|intent| {
                    intent.account_id == failed.account_id && intent.sequence > failed.sequence
                })
            });
            let local_sync_required = pending.deferred_local_sync_required
                || (result.applied && !app.settings_window_mode());
            let refresh_passwords_required = pending.deferred_refresh_passwords_required;
            app.config = result.config;
            app.set_settings_changes_blocked_reason(result.blocked_reason);
            if let Some(status) = result.status.filter(|_| !failed_status_is_superseded) {
                app.set_status(status);
                app.account_toggle_failure_status_sequence = failed_sequence;
            }

            if result.recovery_pending {
                app.queued_account_toggles.clear();
                app.queued_account_transactions.clear();
                app.apply_background_storage_recovery_block();
                if !result.recovery_signal_confirmed {
                    begin_recovery_block(app, ctx);
                }
                return;
            }
            if app.settings_save_fail_closed_reason().is_some() {
                app.queued_account_toggles.clear();
                app.queued_account_transactions.clear();
                return;
            }

            for intent in displayed_intents {
                if failed_sequence == Some(intent.sequence) {
                    continue;
                }
                if intent.pending_after_failure(&app.config.accounts) {
                    record_queued_account_toggle_intent(app, intent);
                }
            }

            if start_account_successor(app, ctx, local_sync_required, refresh_passwords_required) {
                return;
            }

            let follow_up_started = app.queued_account_toggles.is_empty()
                && start_follow_up(app, ctx, local_sync_required, refresh_passwords_required);
            if !follow_up_started
                && app.queued_account_toggles.is_empty()
                && !app.settings_window_mode()
            {
                app.sync_background_saved_config_to_local_worker(refresh_passwords_required);
            }
        }
    }
}

fn start_queued_background_account_transaction(
    app: &mut AutoLoginApp,
    ctx: &egui::Context,
    deferred_local_sync_required: bool,
    deferred_refresh_passwords_required: bool,
) -> bool {
    if app.pending_account_transaction.is_some()
        || app.pending_account_toggle.is_some()
        || app.pending_settings_save.is_some()
        || app.settings_save_fail_closed_reason().is_some()
    {
        return false;
    }
    let Some(next_sequence) = app
        .queued_account_transactions
        .front()
        .map(AccountTransactionIntent::sequence)
    else {
        return false;
    };
    if first_queued_toggle_sequence(app).is_some_and(|sequence| sequence < next_sequence) {
        return false;
    }

    let executor = match app.background_mutation_executor() {
        Ok(executor) => executor,
        Err(error) => {
            tracing::warn!(%error, "The background account transaction executor is unavailable");
            app.queued_account_transactions.clear();
            app.queued_account_toggles.clear();
            app.set_settings_changes_blocked_reason(Some(
                ACCOUNT_TOGGLE_JOB_DISCONNECTED_REASON.to_string(),
            ));
            return false;
        }
    };
    let Some(settings_mutation) = app.reserve_background_settings_mutation() else {
        ctx.request_repaint_after(Duration::from_millis(25));
        return false;
    };
    let mutation_begin = app.prepare_background_settings_mutation_begin();
    let intent = app
        .queued_account_transactions
        .pop_front()
        .expect("the queued account transaction must still exist");
    let base_config = app.config.clone();
    let transaction_config = base_config.clone();
    let settings_window_mode = app.settings_window_mode();
    let repaint = ctx.clone();
    let receiver = match submit_account_transaction_worker(
        executor,
        move || {
            run_account_transaction_job(
                settings_mutation,
                settings_window_mode,
                move || mutation_begin.wait_for_quiescence(),
                single_instance::request_config_reload,
                || {
                    matches!(
                        crate::storage::pending_storage_recovery_is_clear(),
                        Ok(true)
                    ) && matches!(crate::storage::storage_recovery_block_is_clear(), Ok(true))
                },
                move || execute_account_transaction(transaction_config, intent),
                move || signal_account_toggle_recovery_block(settings_window_mode),
            )
        },
        repaint,
    ) {
        Ok(receiver) => receiver,
        Err(error) => {
            tracing::warn!(%error, "Could not submit the background account transaction");
            // Submission consumes and drops any password carried by the intent.
            // No durable work began, but the executor state is now ambiguous;
            // fail closed and discard all remaining secret-bearing intents.
            app.queued_account_transactions.clear();
            app.queued_account_toggles.clear();
            app.reject_background_mutation_submission(
                deferred_local_sync_required,
                deferred_refresh_passwords_required,
            );
            ctx.request_repaint();
            return false;
        }
    };

    app.pending_account_transaction = Some(PendingAccountTransaction {
        receiver,
        base_config,
        deferred_local_sync_required,
        deferred_refresh_passwords_required,
    });
    app.keep_window_open_for_pending_settings_save(ctx);
    ctx.request_repaint();
    true
}

fn submit_account_transaction_worker<J>(
    executor: BackgroundMutationExecutor,
    job: J,
    repaint: egui::Context,
) -> std::io::Result<Receiver<AccountTransactionCompletion>>
where
    J: FnOnce() -> AccountTransactionCompletion + Send + 'static,
{
    let (sender, receiver) = mpsc::sync_channel(1);
    executor.try_submit(move || {
        let completion = job();
        let _ = sender.try_send(completion);
        repaint.request_repaint();
    })?;
    Ok(receiver)
}

fn run_account_transaction_job<B, R, V, T, S>(
    mut settings_mutation: SettingsMutationGuard,
    settings_window_mode: bool,
    begin: B,
    reload: R,
    verify_storage_recovery_clear: V,
    transaction: T,
    signal_recovery_block: S,
) -> AccountTransactionCompletion
where
    B: FnOnce() -> anyhow::Result<()>,
    R: FnOnce() -> anyhow::Result<()>,
    V: FnOnce() -> bool,
    T: FnOnce() -> AccountTransactionResult,
    S: FnOnce() -> anyhow::Result<()>,
{
    if let Err(error) = begin() {
        settings_mutation.finish_unacknowledged_begin();
        return AccountTransactionCompletion::BeginFailed {
            status: format!(
                "The monitor could not pause safely before updating the account: {error}. Restart the app before trying again."
            ),
        };
    }
    settings_mutation.mark_begin_acknowledged();
    settings_mutation.mark_fail_closed();

    let result = transaction();
    let recovery_pending = result.recovery_pending || !verify_storage_recovery_clear();
    if !result.applied && !recovery_pending {
        let blocked_reason = settings_mutation
            .cancel_verified_abort()
            .err()
            .map(|error| {
                tracing::warn!(%error, "The rejected background account transaction could not be cancelled safely");
                ACCOUNT_TOGGLE_CANCEL_FAILED_REASON.to_string()
            });
        return AccountTransactionCompletion::Finished(AccountTransactionJobResult {
            config: result.config,
            status: result.status,
            applied: false,
            refresh_passwords: false,
            recovery_pending: false,
            recovery_signal_confirmed: true,
            blocked_reason,
        });
    }

    settings_mutation.mark_commit_started();
    let mut recovery_signal_confirmed = true;
    let blocked_reason = if recovery_pending {
        if let Err(error) = signal_recovery_block() {
            tracing::warn!(%error, "The background account transaction could not confirm the recovery block");
            recovery_signal_confirmed = false;
        }
        Some(CONFIG_MUTATION_RECOVERY_REASON.to_string())
    } else if settings_window_mode && result.applied {
        reload().err().map(|error| {
            tracing::warn!(%error, "The background account transaction committed, but supervisor reload acknowledgement failed");
            ACCOUNT_TOGGLE_RELOAD_FAILED_REASON.to_string()
        })
    } else {
        None
    };

    AccountTransactionCompletion::Finished(AccountTransactionJobResult {
        config: result.config,
        status: result.status,
        applied: result.applied,
        refresh_passwords: result.refresh_passwords,
        recovery_pending,
        recovery_signal_confirmed,
        blocked_reason,
    })
}

fn execute_account_transaction(
    config: AppConfig,
    intent: AccountTransactionIntent,
) -> AccountTransactionResult {
    match intent {
        AccountTransactionIntent::Save {
            account,
            original,
            password,
            ..
        } => {
            if let Err(status) =
                validate_save_snapshot(&account.id, original.as_deref(), &config.accounts)
            {
                return AccountTransactionResult {
                    config,
                    status: Some(status.to_owned()),
                    applied: false,
                    refresh_passwords: false,
                    recovery_pending: false,
                };
            }
            if account.username.trim().is_empty() {
                return AccountTransactionResult {
                    config,
                    status: Some("Email is required".to_string()),
                    applied: false,
                    refresh_passwords: false,
                    recovery_pending: false,
                };
            }
            #[cfg(target_os = "macos")]
            if let Err(message) = validate_desktop_shortcut(&account, &config.accounts) {
                return AccountTransactionResult {
                    config,
                    status: Some(message),
                    applied: false,
                    refresh_passwords: false,
                    recovery_pending: false,
                };
            }
            if let Err(message) = validate_save_credentials(
                &account,
                &config.accounts,
                original.is_some(),
                password.as_ref().is_some_and(|secret| !secret.is_empty()),
                |saved| saved.enabled,
            ) {
                return AccountTransactionResult {
                    config,
                    status: Some(message.to_owned()),
                    applied: false,
                    refresh_passwords: false,
                    recovery_pending: false,
                };
            }
            let mut state = AccountSaveTransactionState::new(config, password);
            let applied = save_edited_account_transaction(&mut state, &account, original.is_some());
            AccountTransactionResult {
                config: state.config,
                status: state.status_message.map(|(status, _)| status),
                applied,
                refresh_passwords: state.refresh_passwords,
                recovery_pending: state.recovery_pending,
            }
        }
        AccountTransactionIntent::Delete { account_id, .. } => {
            match delete_account_transaction(
                &config,
                &account_id,
                begin_account_delete_journal,
                mark_account_delete_committed_journal,
                delete_account,
                save_config,
                clear_pending_storage_operation,
            ) {
                Ok(outcome) => {
                    let cleanup_warning = if outcome.config_durability_warning
                        || outcome.password_cleanup_warning
                        || outcome.journal_cleanup_warning
                    {
                        false
                    } else {
                        cleanup_unused_fallback_key_material().is_err()
                    };
                    if outcome.config_durability_warning {
                        tracing::warn!(
                            "Account removal committed, but config durability confirmation failed"
                        );
                    } else if outcome.password_cleanup_warning {
                        tracing::warn!(
                            "Account deleted, but saved password cleanup failed after config save"
                        );
                    } else if outcome.journal_cleanup_warning {
                        tracing::warn!("Account deleted, but recovery journal cleanup failed");
                    } else if cleanup_warning {
                        tracing::warn!("Account deleted, but unused fallback key cleanup failed");
                    }
                    let status = account_deletion_status(
                        outcome.config_durability_warning,
                        outcome.password_cleanup_warning,
                        outcome.journal_cleanup_warning,
                        cleanup_warning,
                    )
                    .map(str::to_string);
                    AccountTransactionResult {
                        config: outcome.config,
                        status,
                        applied: true,
                        refresh_passwords: false,
                        recovery_pending: outcome.config_durability_warning
                            || outcome.password_cleanup_warning
                            || outcome.journal_cleanup_warning,
                    }
                }
                Err(status) => AccountTransactionResult {
                    config,
                    status: Some(status),
                    applied: false,
                    refresh_passwords: false,
                    recovery_pending: false,
                },
            }
        }
    }
}

pub(crate) fn poll_background_account_transaction(app: &mut AutoLoginApp, ctx: &egui::Context) {
    if app.pending_account_transaction.is_none() {
        if app.pending_account_toggle.is_none() && app.pending_settings_save.is_none() {
            let _ = start_queued_background_account_work(app, ctx, false, false);
        }
        return;
    }
    let completion = match app
        .pending_account_transaction
        .as_ref()
        .map(|pending| pending.receiver.try_recv())
    {
        None => return,
        Some(Err(TryRecvError::Empty)) => {
            ctx.request_repaint_after(Duration::from_millis(25));
            return;
        }
        Some(Err(TryRecvError::Disconnected)) => None,
        Some(Ok(completion)) => Some(completion),
    };
    let pending = app
        .pending_account_transaction
        .take()
        .expect("a completed account transaction must still be pending");

    let Some(completion) = completion else {
        tracing::error!("The background account transaction disconnected");
        app.queued_account_transactions.clear();
        app.queued_account_toggles.clear();
        app.set_settings_changes_blocked_reason(Some(
            ACCOUNT_TOGGLE_JOB_DISCONNECTED_REASON.to_string(),
        ));
        app.start_background_storage_recovery_signal(ctx);
        return;
    };
    if app.config != pending.base_config {
        tracing::error!("The authoritative config changed during a serialized account transaction");
        app.queued_account_transactions.clear();
        app.queued_account_toggles.clear();
        app.set_settings_changes_blocked_reason(Some(
            ACCOUNT_TOGGLE_JOB_DISCONNECTED_REASON.to_string(),
        ));
        app.start_background_storage_recovery_signal(ctx);
        return;
    }

    match completion {
        AccountTransactionCompletion::BeginFailed { status } => {
            app.queued_account_transactions.clear();
            app.queued_account_toggles.clear();
            app.set_status(status);
            app.set_settings_changes_blocked_reason(Some(
                ACCOUNT_TOGGLE_BEGIN_FAILED_REASON.to_string(),
            ));
        }
        AccountTransactionCompletion::Finished(result) => {
            let local_sync_required = pending.deferred_local_sync_required
                || (result.applied && !app.settings_window_mode());
            let refresh_passwords_required =
                pending.deferred_refresh_passwords_required || result.refresh_passwords;
            app.config = result.config;
            app.set_settings_changes_blocked_reason(result.blocked_reason);
            if let Some(status) = result.status {
                app.set_status(status);
            } else if result.applied {
                app.status_message = None;
            }

            if result.recovery_pending {
                app.queued_account_transactions.clear();
                app.queued_account_toggles.clear();
                app.apply_background_storage_recovery_block();
                if !result.recovery_signal_confirmed {
                    app.start_background_storage_recovery_signal(ctx);
                }
                return;
            }
            if app.settings_save_fail_closed_reason().is_some() {
                app.queued_account_transactions.clear();
                app.queued_account_toggles.clear();
                return;
            }

            // Accepted Save/Delete/toggle work is one FIFO. Drain its next
            // barrier segment before a later coalesced Settings draft so an
            // account transaction cannot be starved by repeated checkbox
            // repaints.
            if start_queued_background_account_work(
                app,
                ctx,
                local_sync_required,
                refresh_passwords_required,
            ) {
                return;
            }
            if crate::ui::settings::start_queued_background_save_after_account_toggle(
                app,
                ctx,
                local_sync_required,
                refresh_passwords_required,
            ) {
                return;
            }
            if !app.settings_window_mode() {
                app.sync_background_saved_config_to_local_worker(refresh_passwords_required);
            }
        }
    }
}

fn run_account_toggle_batch<T>(
    mut config: AppConfig,
    initial_intents: Vec<AccountToggleIntent>,
    intent_receiver: Receiver<AccountToggleIntent>,
    quiet_period: Duration,
    max_coalesce_period: Duration,
    mut transaction: T,
) -> AccountToggleBatchResult
where
    T: FnMut(&AppConfig, usize, &AccountToggleIntent) -> Result<ToggleAccountOutcome, String>,
{
    let mut intents = Vec::new();
    for intent in initial_intents {
        record_latest_account_toggle_intent(&mut intents, intent);
    }
    let mut applied = false;
    let mut config_durability_warning = false;
    let mut journal_cleanup_warning = false;

    loop {
        if max_coalesce_period.is_zero() {
            // Deterministic tests use a zero wait budget but already queued
            // intents must still participate in the same coalesced burst.
            for intent in intent_receiver.try_iter() {
                record_latest_account_toggle_intent(&mut intents, intent);
            }
        } else {
            let coalescing_deadline = Instant::now() + max_coalesce_period;
            loop {
                let remaining = coalescing_deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                match intent_receiver.recv_timeout(quiet_period.min(remaining)) {
                    Ok(intent) => record_latest_account_toggle_intent(&mut intents, intent),
                    Err(_) => break,
                }
            }
        }

        if intents.is_empty() {
            break;
        }
        let burst = std::mem::take(&mut intents);
        for intent in burst {
            let change = match required_account_index(&config.accounts, &intent.account_id) {
                Ok(index) if config.accounts[index].enabled == intent.enabled => continue,
                Ok(index) => transaction(&config, index, &intent),
                Err(message) => Err(message.to_owned()),
            };
            match change {
                Ok(outcome) => {
                    config = outcome.config;
                    applied = true;
                    config_durability_warning |= outcome.config_durability_warning;
                    journal_cleanup_warning |= outcome.journal_cleanup_warning;
                    if config_durability_warning || journal_cleanup_warning {
                        return AccountToggleBatchResult {
                            config,
                            status: account_updated_status(
                                config_durability_warning,
                                journal_cleanup_warning,
                            )
                            .map(str::to_string),
                            applied,
                            failed_intent: None,
                            config_durability_warning,
                            journal_cleanup_warning,
                        };
                    }
                }
                Err(status) => {
                    return AccountToggleBatchResult {
                        config,
                        status: Some(status),
                        applied,
                        failed_intent: Some(intent),
                        config_durability_warning,
                        journal_cleanup_warning,
                    };
                }
            }
        }
    }

    AccountToggleBatchResult {
        config,
        status: None,
        applied,
        failed_intent: None,
        config_durability_warning,
        journal_cleanup_warning,
    }
}

fn toggle_account_transaction<J, M, S, C>(
    config: &AppConfig,
    idx: usize,
    enabled: bool,
    mut begin_journal_op: J,
    mut commit_journal_op: M,
    mut save_config_op: S,
    mut clear_journal_op: C,
) -> Result<ToggleAccountOutcome, String>
where
    J: FnMut(&Account, &Account, bool) -> anyhow::Result<()>,
    M: FnMut(&Account, &Account, bool) -> anyhow::Result<()>,
    S: FnMut(&AppConfig) -> anyhow::Result<()>,
    C: FnMut() -> anyhow::Result<()>,
{
    let Some(before_account) = config.accounts.get(idx).cloned() else {
        return Err("Account no longer exists".to_string());
    };
    let mut after_account = before_account.clone();
    after_account.enabled = enabled;

    if let Err(error) =
        begin_journal_op(&before_account, &after_account, config.settings.use_keyring)
    {
        return Err(storage_prepare_failure_status(
            &error,
            "The account was left unchanged.",
            "Failed to prepare the account update. The account was left unchanged.",
        ));
    }
    if let Err(error) =
        commit_journal_op(&before_account, &after_account, config.settings.use_keyring)
    {
        if config_write_committed(&error) {
            return Err("The account update intent was recorded, but its disk durability could not be confirmed. The account was not changed in this window; recovery remains pending and auto-login will stay stopped until restart.".to_string());
        }
        let journal_cleared = clear_journal_op().is_ok();
        return Err(if journal_cleared {
            "Failed to commit the account update intent. The account was left unchanged."
                .to_string()
        } else {
            "Failed to commit the account update intent. The account was left unchanged, but the prepared recovery journal could not be cleared; restart before changing accounts again.".to_string()
        });
    }

    let mut next_config = config.clone();
    next_config.accounts[idx] = after_account;
    let config_durability_warning = match save_config_op(&next_config) {
        Ok(()) => false,
        Err(error) if config_write_committed(&error) => true,
        // The durable committed intent must win even if config replacement
        // failed before rename. Recovery reapplies the target toggle before
        // the monitor can start, so the in-memory view follows that intent.
        Err(_) => true,
    };
    let journal_cleanup_warning = if config_durability_warning {
        false
    } else {
        clear_journal_op().is_err()
    };

    Ok(ToggleAccountOutcome {
        config: next_config,
        config_durability_warning,
        journal_cleanup_warning,
    })
}

#[derive(Debug)]
struct ToggleAccountOutcome {
    config: AppConfig,
    config_durability_warning: bool,
    journal_cleanup_warning: bool,
}

fn delete_account_transaction<J, M, D, C, R>(
    config: &AppConfig,
    id: &str,
    mut begin_delete_journal_op: J,
    mut commit_delete_journal_op: M,
    mut delete_account_op: D,
    mut save_config_op: C,
    mut clear_journal_op: R,
) -> Result<DeleteAccountOutcome, String>
where
    J: FnMut(&Account, bool) -> anyhow::Result<()>,
    M: FnMut(&Account, bool) -> anyhow::Result<()>,
    D: FnMut(&AccountId) -> anyhow::Result<()>,
    C: FnMut(&AppConfig) -> anyhow::Result<()>,
    R: FnMut() -> anyhow::Result<()>,
{
    let idx = required_account_index(&config.accounts, id)?;
    let account = config.accounts[idx].clone();
    let use_keyring = config.settings.use_keyring;
    if let Err(e) = begin_delete_journal_op(&account, use_keyring) {
        return Err(storage_prepare_failure_status(
            &e,
            "The account was not deleted and saved password storage was left unchanged.",
            "Failed to prepare account removal. The account was not deleted and saved password storage was left unchanged.",
        ));
    }
    if let Err(e) = commit_delete_journal_op(&account, use_keyring) {
        if config_write_committed(&e) {
            return Err("Account removal intent was recorded, but its disk durability could not be confirmed. The account was not changed in this window; recovery remains pending and auto-login will stay stopped until the next launch resolves it.".to_string());
        }
        let journal_cleared = clear_journal_op().is_ok();
        return Err(if journal_cleared {
            "Failed to commit the account removal intent. The account and saved password were left unchanged.".to_string()
        } else {
            "Failed to commit the account removal intent. The account and saved password were left unchanged, but the prepared recovery journal could not be cleared; restart before using auto-login.".to_string()
        });
    }

    let mut next_config = config.clone();
    next_config.accounts.remove(idx);
    let config_durability_warning = match save_config_op(&next_config) {
        Ok(()) => false,
        Err(e) if config_write_committed(&e) => true,
        Err(_) => return Err("Failed to save the account removal. The durable removal intent remains pending; the saved password was retained and auto-login will stay stopped until recovery completes.".to_string()),
    };

    // A committed rename whose parent-directory durability is unconfirmed can
    // still roll back after power loss. Keep the credential and journal until
    // recovery first makes the account removal durable.
    let password_cleanup_warning = if config_durability_warning {
        false
    } else {
        delete_account_op(&account.id).is_err()
    };
    let journal_cleanup_warning = if password_cleanup_warning || config_durability_warning {
        false
    } else {
        clear_journal_op().is_err()
    };
    Ok(DeleteAccountOutcome {
        config: next_config,
        config_durability_warning,
        password_cleanup_warning,
        journal_cleanup_warning,
    })
}

#[derive(Debug)]
struct DeleteAccountOutcome {
    config: AppConfig,
    config_durability_warning: bool,
    password_cleanup_warning: bool,
    journal_cleanup_warning: bool,
}

fn account_updated_status(
    config_durability_warning: bool,
    journal_cleanup_warning: bool,
) -> Option<&'static str> {
    if config_durability_warning {
        Some("Account updated, but disk durability could not be confirmed. Recovery remains pending and auto-login will stay stopped until restart.")
    } else if journal_cleanup_warning {
        Some("Account updated, but recovery journal cleanup is pending. Auto-login will stay stopped until restart.")
    } else {
        None
    }
}

fn account_deletion_status(
    config_durability_warning: bool,
    password_cleanup_warning: bool,
    journal_cleanup_warning: bool,
    fallback_key_cleanup_warning: bool,
) -> Option<&'static str> {
    if config_durability_warning {
        Some(
            "Account deleted, but disk durability could not be confirmed. Cleanup remains pending and will be checked on next launch.",
        )
    } else if password_cleanup_warning {
        Some(
            "Account deleted. Saved password cleanup is still pending and will retry on next launch. Stored credential changes are blocked until recovery completes.",
        )
    } else if journal_cleanup_warning {
        Some(
            "Account deleted. Saved password cleanup succeeded, but recovery journal cleanup is still pending; restart to verify cleanup.",
        )
    } else if fallback_key_cleanup_warning {
        Some(
            "Account deleted. Old fallback key cleanup failed; old key material may require manual cleanup.",
        )
    } else {
        None
    }
}

fn storage_prepare_failure_status(
    error: &anyhow::Error,
    pending_detail: &str,
    fallback: &str,
) -> String {
    if is_pending_storage_operation_in_progress(error) {
        pending_storage_recovery_user_status(pending_detail)
    } else {
        fallback.to_string()
    }
}

pub(super) fn add_account_button(ui: &mut egui::Ui) -> egui::Response {
    use egui::emath::GuiRounding as _;

    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ACCOUNT_TILE_SIZE, ADD_ACCOUNT_DIAMETER),
        egui::Sense::click(),
    );
    let label = "Add Account";
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, response.enabled(), label)
    });
    if ui.is_rect_visible(rect) {
        let shade = if response.is_pointer_button_down_on() {
            0.22
        } else if response.hovered() || response.highlighted() {
            0.10
        } else {
            0.0
        };
        let fill = theme::ACCENT.lerp_to_gamma(egui::Color32::BLACK, shade);
        let icon_rect = egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(16.0))
            .round_to_pixels(ui.pixels_per_point());
        let center = icon_rect.center();
        let painter = ui.painter();
        painter.circle_filled(center, ADD_ACCOUNT_DIAMETER * 0.5, fill);
        egui::Image::new(egui::include_image!("../../assets/icons/plus.svg"))
            .paint_at(ui, icon_rect);
        if response.has_focus() {
            painter.circle_stroke(center, 13.5, egui::Stroke::new(1.0, theme::TEXT));
        }
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
}

struct AccountColumns {
    email: f32,
    state: f32,
    actions: f32,
}

fn show_accounts_header(ui: &mut egui::Ui, can_add: bool) -> egui::Response {
    show_table_row(ui, ADD_ACCOUNT_DIAMETER, |ui, cells| {
        let email_label = cells.email.left() + ACCOUNT_TILE_SIZE + TABLE_SPACING;
        show_cell(
            ui,
            cells.email.with_min_x(email_label.min(cells.email.right())),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.add(egui::Label::new(theme::section_label("EMAIL ADDRESS")).truncate());
            },
        );
        show_cell(
            ui,
            cells.state,
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.add_sized(
                    [ui.available_width(), 22.0],
                    egui::Label::new(theme::section_label("ENABLED")).halign(egui::Align::Center),
                );
            },
        );
        show_cell(
            ui,
            cells.actions.shrink2(egui::vec2(ACCOUNT_TILE_SIZE, 0.0)),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.add_sized(
                    [ui.available_width(), 22.0],
                    egui::Label::new(theme::section_label("ACTIONS")).halign(egui::Align::Center),
                );
            },
        );
        show_cell(
            ui,
            cells
                .actions
                .with_min_x(cells.actions.right() - ACCOUNT_TILE_SIZE),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| ui.add_enabled(can_add, add_account_button),
        )
    })
}

#[derive(Default)]
struct AccountRowActions {
    toggle_enabled: Vec<(AccountId, bool)>,
    edit_account: Option<Account>,
    enter_account: Option<AccountId>,
    confirm_delete_account: Option<String>,
}

#[derive(Clone)]
struct DeviceTask<T>(std::sync::Arc<std::sync::OnceLock<Result<T, String>>>);

impl<T: Send + Sync + 'static> DeviceTask<T> {
    fn start(
        ctx: &egui::Context,
        work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
    ) -> Self {
        let result = std::sync::Arc::new(std::sync::OnceLock::new());
        let completion = std::sync::Arc::clone(&result);
        let repaint = ctx.clone();
        let viewport = ctx.viewport_id();
        if std::thread::Builder::new()
            .name("windows-app-device".into())
            .spawn(move || {
                let _ = completion.set(work().map_err(|error| error.to_string()));
                repaint.request_repaint_of(viewport);
            })
            .is_err()
        {
            let _ = result.set(Err(
                "Could not start the Windows App action. Try again.".into()
            ));
            ctx.request_repaint();
        }
        Self(result)
    }
}

#[derive(Clone)]
struct PendingDeviceLaunch {
    task: DeviceTask<()>,
    started: Instant,
}

fn poll_device_launch(ctx: &egui::Context, app: &mut AutoLoginApp) -> bool {
    let id = egui::Id::new("open_windows_app_device");
    let Some(pending) = ctx.data_mut(|data| data.get_temp::<PendingDeviceLaunch>(id)) else {
        return false;
    };
    let Some(result) = pending.task.0.get() else {
        return true;
    };
    if let Err(message) = result {
        app.set_status(message);
        ctx.request_repaint();
    } else {
        // A launcher can accept the request before the second click of a double-click.
        let remaining = Duration::from_secs(1).saturating_sub(pending.started.elapsed());
        if !remaining.is_zero() {
            ctx.request_repaint_after(remaining);
            return true;
        }
    }
    ctx.data_mut(|data| data.remove::<PendingDeviceLaunch>(id));
    false
}

fn device_needs_setup(account: &Account) -> bool {
    #[cfg(target_os = "windows")]
    {
        !crate::windows_device_launch::validate_target(&account.vm_target)
    }
    #[cfg(target_os = "macos")]
    {
        !crate::desktop_shortcuts::linked_desktop(account)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        account.vm_target.trim().is_empty()
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn open_desktop_by_shortcut(
    ctx: &egui::Context,
    app: &mut AutoLoginApp,
    account_id: &str,
    shortcut: DesktopShortcut,
) {
    if !app.accessibility_ready()
        || app.editing_account.is_some()
        || app.confirm_delete_account.is_some()
        || crate::desktop_shortcuts::bound_account(&app.config.accounts, account_id, shortcut)
            .is_none()
        || poll_device_launch(ctx, app)
    {
        return;
    }
    enter_account(ctx, app, account_id);
}

fn unique_account_index(accounts: &[Account], id: &str) -> Result<Option<usize>, &'static str> {
    if id.is_empty() {
        return Err("Missing account ID");
    }
    let mut matching = accounts
        .iter()
        .enumerate()
        .filter(|(_, account)| account.id == id);
    let index = matching.next().map(|(index, _)| index);
    if matching.next().is_some() {
        return Err("This account cannot be identified uniquely");
    }
    Ok(index)
}

fn required_account_index(accounts: &[Account], id: &str) -> Result<usize, &'static str> {
    unique_account_index(accounts, id)?.ok_or("Account no longer exists")
}

#[cfg(target_os = "macos")]
enum DesktopSelection<'a> {
    Open(crate::macos_ax::desktops::DesktopLaunch),
    Edit(&'a Account),
    Skip,
}

#[cfg(target_os = "macos")]
fn select_desktop<'a>(
    accounts: &'a [Account],
    id: &str,
    shortcut: Option<DesktopShortcut>,
) -> Result<DesktopSelection<'a>, &'static str> {
    let selected = match shortcut {
        Some(chord) => crate::desktop_shortcuts::bound_account(accounts, id, chord),
        None => unique_account_index(accounts, id)?.map(|index| &accounts[index]),
    };
    Ok(match selected {
        None => DesktopSelection::Skip,
        Some(account) if device_needs_setup(account) => DesktopSelection::Edit(account),
        Some(account) => DesktopSelection::Open(
            crate::macos_ax::desktops::DesktopLaunch::for_account(account, accounts),
        ),
    })
}

fn enter_account(ctx: &egui::Context, app: &mut AutoLoginApp, id: &str) {
    #[cfg(target_os = "macos")]
    let launch = match select_desktop(&app.config.accounts, id, None) {
        Ok(DesktopSelection::Open(launch)) => launch,
        Ok(DesktopSelection::Edit(account)) => {
            let focus_request = egui::Id::new(("focus_vm_target", &account.id));
            open_account_editor(ctx, app, account.clone());
            ctx.data_mut(|data| data.insert_temp(focus_request, true));
            return;
        }
        Ok(DesktopSelection::Skip) => return,
        Err(message) => {
            app.set_status(message);
            return;
        }
    };
    #[cfg(not(target_os = "macos"))]
    let Some(account) = app.config.accounts.iter().find(|account| account.id == id) else {
        return;
    };
    #[cfg(not(target_os = "macos"))]
    if device_needs_setup(account) {
        return;
    }
    #[cfg(not(target_os = "macos"))]
    let target = account.vm_target.clone();
    #[cfg(target_os = "windows")]
    let username = account.username.clone();
    let task = DeviceTask::start(ctx, move || {
        #[cfg(target_os = "macos")]
        return launch.open();
        #[cfg(target_os = "windows")]
        return crate::windows_device_launch::open_device(&target, &username);
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            let _ = target;
            anyhow::bail!("Opening a device requires Windows App for macOS or Windows.")
        }
    });
    ctx.data_mut(|data| {
        data.insert_temp(
            egui::Id::new("open_windows_app_device"),
            PendingDeviceLaunch {
                task,
                started: Instant::now(),
            },
        )
    });
}

#[derive(Clone, Copy)]
struct AccountRowControls<'a> {
    toggle: bool,
    enter: bool,
    edit: bool,
    delete: bool,
    edit_disabled_reason: Option<&'a str>,
}

fn show_account_row(
    ui: &mut egui::Ui,
    account: &Account,
    displayed_enabled: bool,
    controls: AccountRowControls<'_>,
    actions: &mut AccountRowActions,
) {
    show_table_row(ui, ACCOUNT_ROW_HEIGHT, |ui, cells| {
        let email = account.username.trim();
        show_cell(
            ui,
            cells.email,
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                account_monogram(ui, account);
                let (name, color) = if email.is_empty() {
                    ("Missing email", theme::MUTED)
                } else {
                    (email, theme::TEXT)
                };
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(name)
                            .size(ACCOUNT_EMAIL_FONT_SIZE)
                            .color(color),
                    )
                    .truncate(),
                )
                .on_hover_text(name);
            },
        );

        show_cell(
            ui,
            egui::Rect::from_center_size(cells.state.center(), crate::ui::toggle::SWITCH_SIZE),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                let mut enabled = displayed_enabled;
                let response = ui
                    .add_enabled_ui(controls.toggle, |ui| {
                        crate::ui::toggle::switch(
                            ui,
                            &mut enabled,
                            &format!("Enable account {email}"),
                        )
                    })
                    .inner;
                if response.changed() {
                    actions.toggle_enabled.push((account.id.clone(), enabled));
                }
            },
        );

        show_cell(
            ui,
            cells.actions,
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                if open_desktop_button(ui, account, controls) {
                    actions.enter_account = Some(account.id.clone());
                }
                copy_email_button(ui, &account.id, email);
                if with_transaction_disabled_reason(
                    account_action_button(ui, AccountActionIcon::Edit, controls.edit)
                        .on_hover_text("Edit account"),
                    controls.edit_disabled_reason,
                )
                .clicked()
                {
                    actions.edit_account = Some(account.clone());
                }
                if with_transaction_disabled_reason(
                    account_action_button(ui, AccountActionIcon::Delete, controls.delete)
                        .on_hover_text("Delete account"),
                    controls.edit_disabled_reason,
                )
                .clicked()
                {
                    actions.confirm_delete_account = Some(account.id.clone());
                }
            },
        );
    });
}

fn copy_email_button(ui: &mut egui::Ui, account_id: &str, email: &str) {
    let feedback_id = egui::Id::new(("account_email_copied", account_id));
    let now = ui.input(|input| input.time);
    let expires_at = ui.data(|data| data.get_temp::<f64>(feedback_id));
    let (icon, tooltip) = match expires_at.filter(|until| *until > now && !email.is_empty()) {
        Some(until) => {
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(until - now));
            (AccountActionIcon::EmailCopied, "Email copied")
        }
        None => (AccountActionIcon::CopyEmail, "Copy email"),
    };
    if account_action_button(ui, icon, !email.is_empty())
        .on_hover_text(tooltip)
        .on_disabled_hover_text("No email to copy")
        .clicked()
    {
        ui.ctx().copy_text(email.to_owned());
        ui.data_mut(|data| data.insert_temp(feedback_id, now + 2.0));
        ui.ctx().request_repaint();
    }
}

fn open_desktop_button(
    ui: &mut egui::Ui,
    account: &Account,
    controls: AccountRowControls<'_>,
) -> bool {
    let needs_setup = device_needs_setup(account);
    if !cfg!(target_os = "macos") && needs_setup {
        // Keep the remaining actions aligned with those of linked accounts.
        ui.add_space(ACCOUNT_TILE_SIZE + ui.spacing().item_spacing.x);
        return false;
    }
    let tip = if needs_setup {
        "Choose the Windows App device for this account"
    } else {
        "Open desktop in Windows App"
    };
    #[cfg(target_os = "macos")]
    let tip_with_shortcut = account
        .desktop_shortcut
        .filter(|_| !needs_setup)
        .map(|shortcut| format!("{tip} ({shortcut})"));
    #[cfg(target_os = "macos")]
    let tip = tip_with_shortcut.as_deref().unwrap_or(tip);
    account_action_button(
        ui,
        AccountActionIcon::OpenDesktop,
        controls.enter && (!needs_setup || controls.edit),
    )
    .on_hover_text(tip)
    .on_disabled_hover_text(if controls.enter {
        controls.edit_disabled_reason.unwrap_or(tip)
    } else {
        "Finish the current action before opening a device"
    })
    .clicked()
}

fn account_initials(email: &str) -> String {
    let local = email.split('@').next().unwrap_or_default();
    let mut words = local
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty());
    let Some(first_word) = words.next() else {
        return String::new();
    };
    let mut letters = first_word.chars();
    let first = letters.next();
    let second = words
        .next()
        .and_then(|word| word.chars().next())
        .or_else(|| letters.next());
    first
        .into_iter()
        .chain(second)
        .flat_map(char::to_uppercase)
        .collect()
}

fn account_monogram(ui: &mut egui::Ui, account: &Account) {
    use egui::Color32;
    let (tile, _) =
        ui.allocate_exact_size(egui::Vec2::splat(ACCOUNT_TILE_SIZE), egui::Sense::hover());
    if !ui.is_rect_visible(tile) {
        return;
    }
    let initials = account_initials(&account.username);
    let colors = windows_app_autologin::account_monogram::colors_for_email(&account.username);
    let [r, g, b] = colors.background;
    let fill = Color32::from_rgb(r, g, b);
    let [r, g, b] = colors.foreground;
    let ink = Color32::from_rgb(r, g, b);
    ui.painter().rect_filled(tile, 9, fill);
    if initials.is_empty() {
        egui::Image::new(egui::include_image!("../../assets/icons/users.svg"))
            .tint(ink)
            .paint_at(ui, tile.shrink(7.0));
    } else {
        ui.painter().text(
            tile.center(),
            egui::Align2::CENTER_CENTER,
            initials,
            egui::FontId::proportional(12.0),
            ink,
        );
    }
}

struct AccountCellRects {
    email: egui::Rect,
    state: egui::Rect,
    actions: egui::Rect,
}

fn show_table_row<R>(
    ui: &mut egui::Ui,
    height: f32,
    add_contents: impl FnOnce(&mut egui::Ui, AccountCellRects) -> R,
) -> R {
    let width = ui.available_width();
    let (row_rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let columns = account_columns(width);
    let spacing = TABLE_SPACING;

    let email = egui::Rect::from_min_size(row_rect.min, egui::vec2(columns.email, height));
    let state = egui::Rect::from_min_size(
        egui::pos2(email.max.x + spacing, row_rect.min.y),
        egui::vec2(columns.state, height),
    );
    let actions = egui::Rect::from_min_size(
        egui::pos2(state.max.x + spacing, row_rect.min.y),
        egui::vec2(columns.actions, height),
    );

    add_contents(
        ui,
        AccountCellRects {
            email,
            state,
            actions,
        },
    )
}

fn show_cell<R>(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    layout: egui::Layout,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    // The row already reserved its full height. Cell contents must not move
    // the table cursor back to the bottom of a shorter, centered control.
    let mut cell = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(layout));
    add_contents(&mut cell)
}

pub(crate) fn main_window_width(ctx: &egui::Context, accounts: &[Account]) -> f32 {
    let longest = ctx.fonts_mut(|fonts| {
        accounts
            .iter()
            .map(|account| {
                fonts
                    .layout_no_wrap(
                        account.username.trim().to_owned(),
                        egui::FontId::proportional(ACCOUNT_EMAIL_FONT_SIZE),
                        theme::TEXT,
                    )
                    .size()
                    .x
            })
            .fold(0.0_f32, f32::max)
    });
    main_window_width_for_email(longest)
}

pub(crate) fn main_window_width_for_email(longest: f32) -> f32 {
    let margins = theme::tab_content_frame().total_margin().sum().x
        + 2.0 * (f32::from(ACCOUNT_ROW_PADDING) + theme::compact_frame().stroke.width);
    let avatar = ACCOUNT_TILE_SIZE + TABLE_SPACING;
    // The email and its column edges can round to different device pixels.
    (margins + FIXED_TABLE_WIDTH + avatar + longest + 1.0)
        .ceil()
        .max(crate::app::MIN_MAIN_WINDOW_WIDTH)
}

fn account_columns(width: f32) -> AccountColumns {
    AccountColumns {
        email: (width - FIXED_TABLE_WIDTH).max(0.0),
        state: STATE_COLUMN_WIDTH,
        actions: ACTIONS_COLUMN_WIDTH,
    }
}

pub(crate) fn focus_account_editor(ctx: &egui::Context) {
    let editor = account_editor_viewport_id();
    ctx.send_viewport_cmd_to(editor, egui::ViewportCommand::Visible(true));
    ctx.send_viewport_cmd_to(editor, egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd_to(editor, egui::ViewportCommand::Focus);
}

fn open_account_editor(ctx: &egui::Context, app: &mut AutoLoginApp, account: Account) {
    // Queue presentation only for an explicit Add/Edit action. The backend
    // applies these commands after it creates the child window.
    focus_account_editor(ctx);
    if app.editing_account.is_some() {
        return;
    }
    tracing::info!("Opening account editor");
    #[cfg(target_os = "macos")]
    ctx.data_mut(|data| {
        data.remove_by_type::<RemotePcLookup>();
        data.remove_by_type::<DeviceTask<DeviceChoices>>();
    });
    forget_password_editor_state(ctx, password_editor_id(&account.id));
    app.account_editor_original = app
        .config
        .accounts
        .iter()
        .any(|saved| saved.id == account.id)
        .then(|| Box::new(account.clone()));
    app.editing_account = Some(account);
    clear_temp_password(app);
    app.show_password = false;
}

fn clear_temp_password(app: &mut AutoLoginApp) {
    app.temp_password = empty_password_buffer();
}

fn empty_password_buffer() -> Zeroizing<String> {
    // Fixed up-front capacity prevents password edits from leaving old heap
    // allocations behind during String growth. Zeroizing wipes the entire
    // capacity when this buffer is replaced or dropped.
    Zeroizing::new(String::with_capacity(PASSWORD_EDITOR_MAX_BYTES))
}

fn password_editor_id(account_id: &str) -> egui::Id {
    egui::Id::new((PASSWORD_EDITOR_ID_SALT, account_id))
}

fn forget_password_editor_state(ctx: &egui::Context, id: egui::Id) {
    ctx.memory_mut(|memory| memory.surrender_focus(id));
    ctx.memory_mut(|memory| memory.surrender_focus(password_visibility_id(id)));
    ctx.data_mut(|data| {
        data.remove::<egui::text_edit::TextEditState>(id);
        data.remove::<String>(id.with("validation"));
    });
}

fn password_visibility_id(password_id: egui::Id) -> egui::Id {
    password_id.with("visibility")
}

pub(super) fn account_editor_input_scope<R>(
    ui: &mut egui::Ui,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    ui.scope(|ui| {
        // Text inputs keep a stable outline while the pointer moves across
        // them. Keyboard focus remains distinct through `selection.stroke`.
        let idle_stroke = egui::Stroke::new(1.0, theme::STROKE);
        let visuals = ui.visuals_mut();
        visuals.text_edit_bg_color = Some(egui::Color32::WHITE);
        visuals.widgets.inactive.weak_bg_fill = egui::Color32::WHITE;
        visuals.widgets.hovered.weak_bg_fill = theme::SURFACE;
        visuals.widgets.active.weak_bg_fill = theme::SURFACE;
        visuals.widgets.active.bg_stroke = visuals.selection.stroke;
        visuals.widgets.open.weak_bg_fill = theme::SURFACE;
        visuals.widgets.open.bg_stroke = visuals.selection.stroke;
        visuals.widgets.inactive.bg_stroke = idle_stroke;
        visuals.widgets.hovered.bg_stroke = idle_stroke;
        add_contents(ui)
    })
}

/// Minimal password input used instead of egui::TextEdit. TextEdit clones its
/// complete backing string every frame for change reporting and its Undoer,
/// even when max_undos is zero. This editor keeps only the Zeroizing backing
/// buffer and consumes/zeroizes owned input-event strings immediately.
///
/// Native windowing/IME layers can still transiently own typed characters
/// before egui delivers them; application code cannot guarantee wiping those
/// platform allocations. In the default masked mode the renderer receives
/// only bullets. Explicit reveal transiently exposes the current password to
/// the renderer, but never includes it in WidgetInfo or persistent widget
/// state.
fn secure_password_editor(
    ui: &mut egui::Ui,
    password: &mut Zeroizing<String>,
    id: egui::Id,
    hint: &str,
    reveal: bool,
    width: f32,
) -> SecurePasswordEditorResponse {
    let desired_size = egui::vec2(width, ACCOUNT_EDITOR_CONTROL_HEIGHT);
    let (_, rect) = ui.allocate_space(desired_size);
    let (text_rect, visibility_rect) = password_editor_regions(rect);
    let field_response = ui.interact(text_rect, id, egui::Sense::click());
    if field_response.clicked() {
        field_response.request_focus();
    }

    if field_response.has_focus() {
        consume_password_input_events(ui.ctx(), password);
        suppress_password_clipboard_output(ui.ctx(), true);
    }

    let visuals = ui.style().interact(&field_response);
    let field_stroke = if field_response.has_focus() {
        ui.visuals().selection.stroke
    } else {
        visuals.bg_stroke
    };
    ui.painter().rect(
        rect,
        visuals.corner_radius,
        ui.visuals().text_edit_bg_color(),
        field_stroke,
        egui::StrokeKind::Inside,
    );
    let password_is_empty = password.is_empty();
    let display = password_editor_display(password.as_str(), reveal, hint);
    let color = if password_is_empty {
        ui.visuals().weak_text_color()
    } else {
        visuals.text_color()
    };
    let text_clip_rect = egui::Rect::from_min_max(
        text_rect.min,
        egui::pos2(text_rect.right() - 4.0, text_rect.bottom()),
    )
    .shrink(1.0);
    let field_painter = ui.painter().with_clip_rect(text_clip_rect);
    let painted_text_rect = field_painter.text(
        text_rect.left_center() + egui::vec2(ui.spacing().button_padding.x, 0.0),
        egui::Align2::LEFT_CENTER,
        display.as_ref(),
        egui::TextStyle::Body.resolve(ui.style()),
        color,
    );
    if field_response.has_focus() {
        let cursor_x = password_editor_cursor_x(text_rect, painted_text_rect, password_is_empty);
        field_painter.vline(
            cursor_x,
            (rect.top() + 4.0)..=(rect.bottom() - 4.0),
            egui::Stroke::new(1.0, visuals.text_color()),
        );
    }
    field_response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, ui.is_enabled(), "Password")
    });
    ui.ctx()
        .accesskit_node_builder(field_response.id, |builder| {
            builder.set_role(egui::accesskit::Role::PasswordInput);
            builder.clear_value();
        });
    let visibility = password_visibility_button(ui, visibility_rect, id, reveal);
    SecurePasswordEditorResponse {
        field: field_response,
        visibility,
    }
}

struct SecurePasswordEditorResponse {
    field: egui::Response,
    visibility: egui::Response,
}

fn password_editor_regions(rect: egui::Rect) -> (egui::Rect, egui::Rect) {
    let visibility_rect = egui::Rect::from_min_max(
        egui::pos2(rect.right() - ACCOUNT_EDITOR_TOGGLE_WIDTH, rect.top()),
        rect.max,
    );
    let text_rect =
        egui::Rect::from_min_max(rect.min, egui::pos2(visibility_rect.left(), rect.bottom()));
    (text_rect, visibility_rect)
}

fn password_editor_display<'a>(password: &'a str, reveal: bool, hint: &'a str) -> Cow<'a, str> {
    if password.is_empty() {
        Cow::Borrowed(hint)
    } else if reveal {
        // Painter::text must build an owned galley for display. Borrow here so
        // this helper itself does not create an additional plaintext copy; the
        // renderer's unavoidable copy is evicted by egui after an unused
        // follow-up frame when reveal is turned off or the editor closes.
        Cow::Borrowed(password)
    } else {
        Cow::Owned(
            std::iter::repeat_n(
                egui::epaint::text::PASSWORD_REPLACEMENT_CHAR,
                password.chars().count(),
            )
            .collect(),
        )
    }
}

fn password_editor_cursor_x(
    field_rect: egui::Rect,
    painted_text_rect: egui::Rect,
    password_is_empty: bool,
) -> f32 {
    let mask_end = if password_is_empty {
        painted_text_rect.left()
    } else {
        painted_text_rect.right()
    };
    mask_end.min(field_rect.right() - 5.0)
}

fn consume_password_input_events(ctx: &egui::Context, password: &mut Zeroizing<String>) {
    ctx.input_mut(|input| {
        let events = std::mem::take(&mut input.events);
        let mut retained = Vec::with_capacity(events.len());
        for event in events {
            match event {
                egui::Event::Text(mut text) | egui::Event::Paste(mut text) => {
                    append_password_input(password, &text);
                    text.zeroize();
                }
                egui::Event::Ime(egui::ImeEvent::Commit(mut text)) => {
                    append_password_input(password, &text);
                    text.zeroize();
                }
                egui::Event::Ime(egui::ImeEvent::Preedit(mut text)) => {
                    // Do not retain composition plaintext in widget state.
                    text.zeroize();
                }
                egui::Event::Copy | egui::Event::Cut => {}
                egui::Event::Key {
                    key: egui::Key::Backspace | egui::Key::Delete,
                    pressed: true,
                    ..
                } => pop_password_char(password),
                other => retained.push(other),
            }
        }
        input.events = retained;

        // InputState keeps a clone of every RawInput event for the lifetime of
        // the frame. Consuming `input.events` alone therefore leaves a second
        // plaintext password copy behind. Scrub that clone without processing
        // it again; non-secret events remain available to egui.
        scrub_password_event_copies(&mut input.raw.events);
    });
}

fn scrub_password_event_copies(events: &mut Vec<egui::Event>) {
    let raw_events = std::mem::take(events);
    let mut retained = Vec::with_capacity(raw_events.len());
    for event in raw_events {
        match event {
            egui::Event::Text(mut text)
            | egui::Event::Paste(mut text)
            | egui::Event::Ime(egui::ImeEvent::Preedit(mut text))
            | egui::Event::Ime(egui::ImeEvent::Commit(mut text)) => text.zeroize(),
            egui::Event::Copy | egui::Event::Cut => {}
            other => retained.push(other),
        }
    }
    *events = retained;
}

fn append_password_input(password: &mut String, input: &str) {
    for character in input
        .chars()
        .filter(|character| !matches!(character, '\r' | '\n'))
    {
        if password.len() + character.len_utf8() > PASSWORD_EDITOR_MAX_BYTES {
            break;
        }
        password.push(character);
    }
}

fn pop_password_char(password: &mut String) {
    let Some((new_len, _)) = password.char_indices().next_back() else {
        return;
    };
    // String::truncate leaves removed bytes initialized in spare capacity.
    // Wipe the removed UTF-8 codepoint before shortening the allocation.
    unsafe {
        let bytes = password.as_mut_vec();
        bytes[new_len..].zeroize();
        bytes.truncate(new_len);
    }
}

fn suppress_password_clipboard_output(ctx: &egui::Context, password_field_has_focus: bool) {
    if !password_field_has_focus {
        return;
    }

    ctx.output_mut(|output| {
        output
            .commands
            .retain(|command| !matches!(command, egui::OutputCommand::CopyText(_)));
    });
}

fn show_delete_confirmation(
    ui: &mut egui::Ui,
    app: &mut AutoLoginApp,
    account_to_delete: &mut Option<AccountId>,
) {
    let Some(account_id) = app.confirm_delete_account.clone() else {
        return;
    };

    let account = match unique_account_index(&app.config.accounts, &account_id) {
        Ok(Some(index)) => &app.config.accounts[index],
        Ok(None) => {
            app.confirm_delete_account = None;
            return;
        }
        Err(message) => {
            app.confirm_delete_account = None;
            app.set_status(message);
            return;
        }
    };

    let frame = theme::glass_frame()
        .corner_radius(10)
        .shadow(ui.visuals().popup_shadow);
    let dialog = egui::Modal::new(egui::Id::new("delete_account_confirmation"))
        .frame(frame)
        .backdrop_color(theme::TEXT.gamma_multiply(0.2))
        .show(ui.ctx(), |ui| {
            ui.set_width(360.0);
            let close = theme::tab_heading(ui, "Delete account?", |ui| {
                account_action_button(ui, AccountActionIcon::CloseDialog, true)
                    .on_hover_text("Close dialog")
            });
            ui.horizontal(|ui| {
                account_monogram(ui, account);
                let name = account.display_name();
                ui.add(egui::Label::new(&name).truncate())
                    .on_hover_text(name);
            });
            ui.label(theme::muted(
                "The password saved in AutoLogin is also deleted.",
            ));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let size = egui::vec2(82.0, 30.0);
                    let delete = ui.add_enabled(
                        app.account_transaction_ready(),
                        theme::danger_button("Delete").min_size(size),
                    );
                    let delete = with_transaction_disabled_reason(
                        delete,
                        app.config_mutations_disabled_reason(),
                    );
                    if delete.clicked() {
                        *account_to_delete = Some(account_id.clone());
                    }
                    if ui
                        .add_sized(size, theme::secondary_button("Cancel"))
                        .clicked()
                    {
                        ui.close();
                    }
                });
            });
            if close.clicked() {
                ui.close();
            }
        });

    if dialog.should_close() {
        app.confirm_delete_account = None;
    }
}

pub(crate) fn account_editor_viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("account_editor_window")
}

pub(crate) fn show_account_editor(ctx: &egui::Context, app: &mut AutoLoginApp) {
    let Some(mut account) = app.editing_account.take() else {
        return;
    };
    let is_existing = app.account_editor_original.is_some();
    let title = if is_existing {
        "Edit Account"
    } else {
        "Add Account"
    };
    let initial_height = if cfg!(target_os = "macos") {
        500.0
    } else {
        173.0
    };
    let height = app.account_editor_height.unwrap_or(initial_height);
    let viewport = egui::ViewportBuilder::default()
        .with_title(title)
        .with_inner_size([ACCOUNT_EDITOR_WIDTH, height])
        .with_clamp_size_to_monitor_size(true)
        .with_resizable(false)
        .with_maximize_button(false)
        .with_active(true);

    let mut close_editor = false;
    ctx.show_viewport_immediate(account_editor_viewport_id(), viewport, |ui, class| {
        if close_editor {
            return;
        }
        close_editor = class == egui::ViewportClass::Immediate
            && ui.input(|input| input.viewport().close_requested());
        if !close_editor {
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(theme::SURFACE)
                        .inner_margin(ACCOUNT_EDITOR_MARGIN),
                )
                .show_inside(ui, |ui| {
                    let body = egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            close_editor =
                                account_editor_contents(ui, app, &mut account, is_existing);
                        });
                    // Keep room for inline validation, including wrapped messages.
                    let measured =
                        (body.content_size.y + 2.0 * f32::from(ACCOUNT_EDITOR_MARGIN)).ceil();
                    if !close_editor && !ui.ctx().will_discard() && measured != height {
                        app.account_editor_height = Some(measured);
                        ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                    }
                });
        }
        if close_editor {
            #[cfg(target_os = "macos")]
            shortcut_editor::close(ui.ctx());
            #[cfg(target_os = "macos")]
            ui.ctx().data_mut(|data| {
                data.remove_by_type::<RemotePcLookup>();
                data.remove_by_type::<DeviceTask<DeviceChoices>>();
            });
            forget_password_editor_state(ui.ctx(), password_editor_id(&account.id));
            clear_temp_password(app);
            app.show_password = false;
        }
    });

    if close_editor {
        // Omitting the child on the next root pass destroys its native window.
        app.account_editor_original = None;
        app.account_editor_height = None;
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    } else {
        app.editing_account = Some(account);
    }
}

fn account_editor_contents(
    ui: &mut egui::Ui,
    app: &mut AutoLoginApp,
    account: &mut Account,
    is_existing: bool,
) -> bool {
    let window_focused = ui.input(|input| input.focused);
    if app.show_password
        && (!window_focused
            || ui.input(|input| input.events.contains(&egui::Event::WindowFocused(false))))
    {
        app.show_password = false;
    }
    #[cfg(target_os = "macos")]
    shortcut_editor::poll(ui.ctx(), account, &app.config.accounts);
    if !egui::Popup::is_any_open(ui.ctx())
        && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        return true;
    }

    let password_editor_id = password_editor_id(&account.id);
    ui.spacing_mut().item_spacing = egui::Vec2::splat(f32::from(ACCOUNT_EDITOR_SPACING));
    account_editor_card(ui, "SIGN-IN", |ui| {
        account_editor_fields(ui, "account_sign_in_fields", |ui, field_width| {
            let label = account_editor_field_label(ui, "Email");
            ui.add_sized(
                [field_width, ACCOUNT_EDITOR_CONTROL_HEIGHT],
                egui::TextEdit::singleline(&mut account.username)
                    .margin(egui::Margin::symmetric(
                        ui.spacing().button_padding.x as i8,
                        2,
                    ))
                    .vertical_align(egui::Align::Center)
                    .hint_text("user@domain.com"),
            )
            .labelled_by(label.id);
            ui.end_row();

            let label = account_editor_field_label(ui, "Password");
            let mut password_response = secure_password_editor(
                ui,
                &mut app.temp_password,
                password_editor_id,
                if is_existing {
                    "Leave blank to keep saved password"
                } else {
                    "Password"
                },
                app.show_password,
                field_width,
            );
            password_response.field = password_response.field.labelled_by(label.id);
            let tooltip = if app.show_password {
                "Hide password"
            } else {
                "Show password"
            };
            if password_response
                .visibility
                .on_hover_text(tooltip)
                .clicked()
                && window_focused
            {
                app.show_password = !app.show_password;
                password_response.field.request_focus();
                ui.ctx().request_repaint();
            }
            ui.end_row();
        });
    });

    #[cfg(target_os = "macos")]
    account_editor_card(ui, "CONNECTION", |ui| {
        let account_count = app.config.accounts.len() + usize::from(!is_existing);
        account_editor_fields(ui, "account_connection_fields", |ui, width| {
            show_device_target_field(ui, account, width, account_count);
            ui.end_row();

            let label = account_editor_field_label(ui, "Remote PC");
            remote_pc_display(ui, &account.remote_pc, width).labelled_by(label.id);
            ui.end_row();
        });
        remote_pc_import::show_result(ui, account);
        show_locked_vm_reconnect(
            ui,
            account,
            crate::macos_lock_screen::supported(),
            crate::macos_lock_screen::screen_recording_allowed,
            crate::macos_lock_screen::request_screen_recording_on_opt_in,
            crate::macos_lock_screen::open_screen_recording_settings,
        );
        if account.has_vm_device() {
            account_editor_switch(
                ui,
                &mut account.move_mouse_in_vm,
                true,
                "Move mouse in VM",
                "Move the pointer in the selected VM every 4 minutes.",
                |ui| {
                    account_info_button(
                        ui,
                        "Move mouse in VM",
                        VM_MOUSE_HELP,
                        &[("Which window", "AutoLogin matches the window to your selected VM device until the window closes.")],
                    )
                },
            );
        }

        ui.add(egui::Separator::default().spacing(1.0));
        account_editor_fields(ui, "account_shortcut_field", |ui, width| {
            shortcut_editor::field(ui, account, width);
            ui.end_row();
        });
        if shortcut_editor::has_feedback(ui.ctx()) {
            account_editor_field_note(ui, shortcut_editor::feedback);
        }
    });

    #[cfg(target_os = "macos")]
    account_editor_card(ui, "2FA", |ui| {
        account_editor_switch(
            ui,
            &mut account.iphone_authenticator_enabled,
            true,
            "Use iPhone",
            "Use the iPhone selected in Settings for this account.",
            |ui| {
                account_info_button(
                    ui,
                    "Use iPhone",
                    ACCOUNT_2FA_HELP,
                    &[
                        (
                            "On your iPhone",
                            "Keep it unlocked. Use Face ID if prompted.",
                        ),
                        ("Device", "Choose your iPhone in Settings → 2FA → Devices."),
                    ],
                )
            },
        );
    });

    let feedback_id = password_editor_id.with("validation");
    if let Some(message) = ui.ctx().data(|data| data.get_temp::<String>(feedback_id)) {
        ui.add(egui::Label::new(egui::RichText::new(message).color(theme::DANGER)).wrap());
    }
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let ready = app.account_transaction_ready();
            let save = ui.add_enabled(
                ready,
                theme::primary_button("Save").min_size(egui::vec2(82.0, 30.0)),
            );
            let save = with_transaction_disabled_reason(
                save,
                (!ready)
                    .then(|| app.config_mutations_disabled_reason())
                    .flatten(),
            );
            let cancel = ui.add_sized([82.0, 30.0], theme::secondary_button("Cancel"));
            if save.clicked() {
                match save_edited_account(app, ui.ctx(), account) {
                    Ok(()) => return true,
                    Err(message) => {
                        ui.ctx()
                            .data_mut(|data| data.insert_temp(feedback_id, message));
                        ui.ctx().request_repaint();
                    }
                }
            }
            cancel.clicked()
        })
        .inner
    })
    .inner
}

fn account_editor_card(ui: &mut egui::Ui, section: &str, contents: impl FnOnce(&mut egui::Ui)) {
    theme::compact_frame()
        .inner_margin(ACCOUNT_EDITOR_SPACING)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(theme::section_label(section));
            contents(ui);
        });
}

fn account_editor_fields(
    ui: &mut egui::Ui,
    id: &'static str,
    rows: impl FnOnce(&mut egui::Ui, f32),
) {
    let spacing = ui.spacing().item_spacing;
    let width = ui.available_width() - ACCOUNT_EDITOR_LABEL_WIDTH - spacing.x;
    account_editor_input_scope(ui, |ui| {
        egui::Grid::new(id)
            .num_columns(2)
            .spacing(spacing)
            .show(ui, |ui| rows(ui, width));
    });
}

#[cfg(target_os = "macos")]
fn account_info_button(ui: &mut egui::Ui, title: &str, summary: &str, sections: &[(&str, &str)]) {
    let label = format!("About {title}");
    let icon = theme::toolbar_icon(egui::include_image!("../../assets/icons/info.svg"))
        .alt_text(&label)
        .tint(theme::MUTED);
    let response = account_editor_input_scope(ui, |ui| {
        ui.spacing_mut().button_padding = egui::Vec2::ZERO;
        ui.add_sized(
            egui::vec2(24.0, ACCOUNT_EDITOR_CONTROL_HEIGHT),
            egui::Button::new(icon).frame_when_inactive(false),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
    })
    .inner;
    let frame = egui::Frame::popup(ui.style())
        .inner_margin(12)
        .corner_radius(8);
    let content_width =
        (ui.ctx().content_rect().width() - frame.total_margin().sum().x).clamp(1.0, 320.0);
    let popup = egui::Popup::from_toggle_button_response(&response)
        .align(egui::emath::RectAlign::BOTTOM_START)
        .gap(4.0)
        .frame(frame)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    let shown = popup.show(|ui| {
        ui.set_width(content_width);
        ui.spacing_mut().item_spacing.y = 3.0;
        let heading = |text: &str, size, color| {
            egui::RichText::new(text)
                .text_style(egui::TextStyle::Button)
                .size(size)
                .color(color)
        };
        let paragraph = |text: &str| {
            egui::Label::new(egui::RichText::new(text).size(13.0).color(theme::TEXT)).wrap()
        };
        ui.label(heading(title, 16.0, theme::TEXT));
        ui.add(paragraph(summary));
        ui.add(egui::Separator::default().spacing(10.0));
        for (index, &(label, body)) in sections.iter().enumerate() {
            if index > 0 {
                ui.add_space(5.0);
            }
            ui.label(heading(label, 12.0, theme::MUTED));
            ui.add(paragraph(body));
        }
    });
    if shown.is_none() {
        response.on_hover_text(label);
    }
}

#[cfg(target_os = "macos")]
fn account_editor_field_note(ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: (ACCOUNT_EDITOR_LABEL_WIDTH + ui.spacing().item_spacing.x) as i8,
            ..egui::Margin::ZERO
        })
        .show(ui, contents);
}

#[cfg(target_os = "macos")]
fn account_editor_switch(
    ui: &mut egui::Ui,
    value: &mut bool,
    enabled: bool,
    label: &str,
    hint: &str,
    after_label: impl FnOnce(&mut egui::Ui),
) -> bool {
    use crate::ui::toggle;
    // Align the painted track with the fields while keeping its full hit area.
    let inset = (toggle::SWITCH_SIZE.x - toggle::SWITCH_TRACK_SIZE.x) * 0.5;
    egui::Frame::new()
        .inner_margin(egui::Margin {
            right: -(inset as i8),
            ..egui::Margin::ZERO
        })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = ACCOUNT_EDITOR_LABEL_ICON_GAP;
            toggle::labeled_switch(
                ui,
                value,
                enabled,
                label,
                hint,
                toggle::SWITCH_SIZE.y,
                after_label,
            )
        })
        .inner
}

#[cfg(target_os = "macos")]
fn account_editor_help(ui: &mut egui::Ui, message: &str) {
    ui.add(egui::Label::new(egui::RichText::new(message).small().color(theme::MUTED)).wrap());
}

#[cfg(target_os = "macos")]
fn show_locked_vm_reconnect(
    ui: &mut egui::Ui,
    account: &mut Account,
    supported: bool,
    permission_allowed: impl FnOnce() -> bool,
    request_permission: impl FnOnce() -> bool,
    open_settings: impl FnOnce() -> bool,
) {
    if device_needs_setup(account) {
        return;
    }
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let label = "Reconnect when locked";
        let hint = "Reconnect this desktop when Windows shows the password screen.";
        let enabled = supported || account.reconnect_locked_vm;
        let changed = account_editor_switch(
            ui,
            &mut account.reconnect_locked_vm,
            enabled,
            label,
            hint,
            |ui| {
                account_info_button(
                    ui,
                    label,
                    RECONNECT_HELP,
                    &[("When it runs", "Monitor can check a window behind other apps on the current desktop. A full-screen VM must be in front. Reconnecting brings Windows App forward.")],
                )
            },
        );
        if !supported {
            account_editor_help(ui, "Automatic reconnect requires macOS 14 or later.");
            return;
        }
        if account.reconnect_locked_vm {
            // While the editor is open, notice changes in System Settings without
            // consulting the macOS permission service on every animation frame.
            let permission_id = egui::Id::new(SCREEN_RECORDING_PERMISSION_CACHE);
            let cached = ui
                .ctx()
                .data(|data| data.get_temp::<(Instant, bool)>(permission_id));
            let allowed = match cached {
                Some((checked, allowed)) if !changed && checked.elapsed() < Duration::from_secs(2) => {
                    allowed
                }
                _ => {
                    let allowed = permission_allowed() || (changed && request_permission());
                    ui.ctx()
                        .data_mut(|data| data.insert_temp(permission_id, (Instant::now(), allowed)));
                    allowed
                }
            };
            if !allowed {
                account_editor_help(ui, "Allow Screen Recording for Windows App AutoLogin.");
                let open_failed = permission_id.with("open_settings_failed");
                if theme::settings_button(ui, "Open System Settings…").clicked() {
                    let failed = !open_settings();
                    ui.ctx()
                        .data_mut(|data| data.insert_temp(open_failed, failed));
                }
                if ui.ctx().data(|data| data.get_temp(open_failed)) == Some(true) {
                    account_editor_help(
                        ui,
                        "Open Privacy & Security → Screen & System Audio Recording in System Settings.",
                    );
                }
                ui.ctx().request_repaint_after(Duration::from_secs(2));
            }
        }
    });
}

#[cfg(target_os = "macos")]
fn remote_pc_display(ui: &mut egui::Ui, host: &str, width: f32) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(width, ACCOUNT_EDITOR_CONTROL_HEIGHT),
        egui::Sense::hover(),
    );
    ui.painter().rect_filled(
        rect,
        ui.visuals().widgets.inactive.corner_radius,
        theme::SURFACE,
    );
    let content = rect.shrink2(egui::vec2(ui.spacing().button_padding.x, 0.0));
    let mut cell = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(content)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let text = if host.is_empty() {
        egui::RichText::new("No address").color(theme::MUTED)
    } else {
        egui::RichText::new(host).color(theme::TEXT)
    };
    cell.add(
        egui::Label::new(text)
            .selectable(!host.is_empty())
            .truncate(),
    )
}

#[cfg(target_os = "macos")]
fn show_device_target_field(
    ui: &mut egui::Ui,
    account: &mut Account,
    field_width: f32,
    account_count: usize,
) {
    let label = account_editor_label_slot(ui, |ui| {
        ui.spacing_mut().item_spacing.x = ACCOUNT_EDITOR_LABEL_ICON_GAP;
        let label = ui.label("VM device");
        let note = if account_count <= 1 {
            "With one account, the address is optional."
        } else {
            "With multiple accounts, the address identifies the locked desktop."
        };
        account_info_button(
            ui,
            "VM device",
            "Enter and your shortcut open this desktop.",
            &[
                (
                    "Remote PC",
                    "Choosing a desktop imports its address from Windows App.",
                ),
                ("Reconnect", note),
            ],
        );
        label
    });
    let response = show_device_picker(
        ui,
        account,
        field_width,
        crate::macos_lock_screen::request_screen_recording_for_reconnect,
    )
    .labelled_by(label.id);
    let focus_request = egui::Id::new(("focus_vm_target", &account.id));
    if ui
        .ctx()
        .data_mut(|data| data.remove_temp::<bool>(focus_request))
        == Some(true)
    {
        response.request_focus();
    }
}

#[cfg(target_os = "macos")]
pub(super) fn account_picker_button(
    ui: &mut egui::Ui,
    popup_id: egui::Id,
    selection: &str,
    field_width: f32,
) -> egui::Response {
    let mut button = egui::Button::new(selection)
        .right_text(
            egui::Image::new(egui::include_image!("../../assets/icons/caret-down.svg"))
                .fit_to_exact_size(egui::Vec2::splat(14.0)),
        )
        .image_tint_follows_text_color(true)
        .truncate();
    if egui::Popup::is_id_open(ui.ctx(), popup_id) {
        button = button.stroke(ui.visuals().selection.stroke);
    }
    let response = ui.add_sized([field_width, ACCOUNT_EDITOR_CONTROL_HEIGHT], button);
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::new(egui::WidgetType::ComboBox);
        info.enabled = response.enabled();
        info.current_text_value = Some(selection.to_owned());
        info
    });
    response
}

#[cfg(target_os = "macos")]
fn show_device_picker(
    ui: &mut egui::Ui,
    account: &mut Account,
    field_width: f32,
    request_reconnect_permission: impl FnOnce() -> bool,
) -> egui::Response {
    let id = egui::Id::new(("windows_app_devices", &account.id));
    let selection = if device_needs_setup(account) {
        "Choose device…".to_owned()
    } else if account.vm_profile.is_empty() {
        account.vm_target.clone()
    } else {
        format!("{} · {}", account.vm_target, account.vm_profile)
    };
    let popup_id = id.with("menu");
    let response = account_picker_button(ui, popup_id, &selection, field_width);
    let frame = egui::Frame::popup(ui.style())
        .inner_margin(8)
        .corner_radius(9)
        .stroke(egui::Stroke::new(1.0, theme::STROKE));
    let margins = frame.total_margin().sum();
    let viewport = ui.ctx().content_rect();
    let room =
        (viewport.bottom() - response.rect.bottom()).max(response.rect.top() - viewport.top());
    let mut device_selected = false;
    egui::Popup::menu(&response)
        .id(popup_id)
        .width(field_width)
        .frame(frame)
        .layout(egui::Layout::top_down(egui::Align::Min))
        .style(theme::picker_popup_style)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_width(field_width - margins.x);
            let top = ui.cursor().top();
            let task = ui
                .ctx()
                .data_mut(|data| data.get_temp::<DeviceTask<DeviceChoices>>(id));
            let result = task.as_ref().and_then(|task| task.0.get());
            let (refresh, clear) = ui
                .horizontal(|ui| {
                    let icon =
                        theme::toolbar_icon(egui::include_image!("../../assets/icons/refresh.svg"))
                            .tint(theme::ACCENT);
                    let refresh = ui
                        .add_enabled(
                            result.is_some(),
                            egui::Button::image_and_text(
                                icon,
                                egui::RichText::new("Refresh devices")
                                    .small()
                                    .color(theme::ACCENT),
                            )
                            .frame_when_inactive(false),
                        )
                        .clicked();
                    let clear = (!account.vm_target.is_empty()
                        || !account.vm_profile.is_empty()
                        || !account.remote_pc.is_empty())
                        && ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new("Clear selection")
                                        .small()
                                        .color(theme::MUTED),
                                )
                                .frame_when_inactive(false),
                            )
                            .clicked();
                    (refresh, clear)
                })
                .inner;
            if clear {
                account.vm_target.clear();
                account.vm_profile.clear();
                account.vm_device_id.clear();
                account.remote_pc.clear();
                shortcut_editor::close(ui.ctx());
                ui.close();
                return;
            }
            ui.separator();
            if refresh || task.is_none() {
                let task = DeviceTask::start(ui.ctx(), crate::macos_ax::desktops::device_choices);
                ui.ctx().data_mut(|data| data.insert_temp(id, task));
                account_editor_help(ui, "Reading Windows App devices…");
                return;
            }
            match result {
                Some(Ok(choices)) => {
                    // The menu may have opened with just the loading message. Size the list
                    // against the viewport, independently of that earlier popup height.
                    let list_height = (room - margins.y - (ui.cursor().top() - top)).max(0.0);
                    egui::ScrollArea::vertical()
                        .id_salt(id)
                        .min_scrolled_height(list_height)
                        .max_height(list_height)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            let picked_open =
                                show_device_group(ui, "Open windows", &choices.open, account);
                            let picked_saved =
                                show_device_group(ui, "Saved desktops", &choices.saved, account);
                            device_selected = picked_open || picked_saved;
                            if choices.open.is_empty()
                                && choices.saved.is_empty()
                                && choices.notices.is_empty()
                            {
                                account_editor_help(ui, "No Windows App desktops found.");
                            }
                            if !choices.notices.is_empty() {
                                egui::Frame::new()
                                    .fill(theme::SURFACE)
                                    .corner_radius(6)
                                    .inner_margin(egui::Margin::symmetric(8, 6))
                                    .show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        for notice in &choices.notices {
                                            account_editor_help(ui, notice);
                                        }
                                    });
                            }
                        });
                }
                Some(Err(error)) => {
                    account_editor_help(ui, error);
                }
                None => {
                    account_editor_help(ui, "Reading Windows App devices…");
                }
            }
        });
    if device_selected && account.reconnect_locked_vm {
        let allowed = request_reconnect_permission();
        ui.ctx().data_mut(|data| {
            data.insert_temp(
                egui::Id::new(SCREEN_RECORDING_PERMISSION_CACHE),
                (Instant::now(), allowed),
            );
        });
    }
    if device_selected {
        remote_pc_import::selection_changed(ui.ctx(), account);
    }
    response.on_hover_text(if device_needs_setup(account) {
        "Choose the desktop to open for this account.".to_owned()
    } else {
        selection
    })
}

#[cfg(target_os = "macos")]
fn show_device_group(
    ui: &mut egui::Ui,
    heading: &str,
    devices: &[DeviceChoice],
    account: &mut Account,
) -> bool {
    if devices.is_empty() {
        return false;
    }
    ui.label(theme::section_label(heading));
    for device in devices {
        let selected = account.vm_target == device.name
            && (account.vm_device_id == device.id
                || (account.vm_device_id.is_empty() && account.vm_profile == device.owner));
        let label = device.picker_label(devices);
        let icon = theme::toolbar_icon(egui::include_image!("../../assets/icons/desktop.svg"))
            .tint(if selected {
                theme::ACCENT
            } else {
                theme::MUTED
            });
        let button = ui.add_enabled(
            !device.ambiguous,
            egui::Button::selectable(selected, (icon, &label))
                .min_size(egui::vec2(ui.available_width(), 28.0))
                .truncate(),
        );
        if button
            .on_hover_text(&label)
            .on_disabled_hover_text(
                "Several open windows have this title. Select the intended window in Windows App.",
            )
            .clicked()
        {
            if let Some(host) = &device.remote_pc {
                account.remote_pc.clone_from(host);
            } else if !selected || account.vm_profile != device.owner {
                account.remote_pc.clear();
            }
            account.vm_device_id.clone_from(&device.id);
            account.vm_target.clone_from(&device.name);
            account.vm_profile.clone_from(&device.owner);
            ui.close();
            return true;
        }
    }
    false
}

fn account_editor_field_label(ui: &mut egui::Ui, text: &str) -> egui::Response {
    account_editor_label_slot(ui, |ui| ui.label(text))
}

fn account_editor_label_slot(
    ui: &mut egui::Ui,
    content: impl FnOnce(&mut egui::Ui) -> egui::Response,
) -> egui::Response {
    let slot_size = egui::vec2(ACCOUNT_EDITOR_LABEL_WIDTH, ACCOUNT_EDITOR_CONTROL_HEIGHT);
    ui.allocate_ui_with_layout(
        slot_size,
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_size(slot_size);
            content(ui)
        },
    )
    .inner
}

#[derive(Clone, Copy)]
enum AccountActionIcon {
    OpenDesktop,
    CopyEmail,
    EmailCopied,
    Edit,
    Delete,
    CloseDialog,
}

fn account_action_button(
    ui: &mut egui::Ui,
    icon: AccountActionIcon,
    enabled: bool,
) -> egui::Response {
    let (uri, bytes, label, accent, soft) = match icon {
        AccountActionIcon::OpenDesktop => (
            "bytes://icons/open-desktop.svg",
            OPEN_DESKTOP_ICON,
            "Open desktop",
            theme::ACCENT,
            theme::ACCENT_SOFT,
        ),
        AccountActionIcon::CopyEmail => (
            "bytes://icons/copy.svg",
            COPY_EMAIL_ICON,
            "Copy email",
            theme::ACCENT,
            theme::ACCENT_SOFT,
        ),
        AccountActionIcon::EmailCopied => (
            "bytes://icons/check.svg",
            CHECK_ICON,
            "Email copied",
            theme::ACCENT,
            theme::ACCENT_SOFT,
        ),
        AccountActionIcon::Edit => (
            "bytes://icons/pencil.svg",
            PENCIL_ICON,
            "Edit account",
            theme::ACCENT,
            theme::ACCENT_SOFT,
        ),
        AccountActionIcon::Delete => (
            "bytes://icons/x.svg",
            REMOVE_ACCOUNT_ICON,
            "Delete account",
            theme::DANGER,
            theme::DANGER_SOFT,
        ),
        AccountActionIcon::CloseDialog => (
            "bytes://icons/x.svg",
            REMOVE_ACCOUNT_ICON,
            "Close dialog",
            theme::ACCENT,
            theme::ACCENT_SOFT,
        ),
    };
    let response = ui.add_enabled(enabled, |ui: &mut egui::Ui| {
        let (rect, response) =
            ui.allocate_exact_size(egui::Vec2::splat(ACCOUNT_TILE_SIZE), egui::Sense::click());
        let hovered = response.hover_pos().is_some_and(|pos| rect.contains(pos));
        if ui.is_rect_visible(rect) {
            let focused = response.enabled() && response.has_focus();
            let hover = ui.ctx().animate_bool_responsive(
                response.id,
                response.enabled() && (hovered || response.highlighted() || focused),
            );
            let (fill, tint) = if response.is_pointer_button_down_on() {
                (soft.lerp_to_gamma(accent, 0.16), accent)
            } else {
                (
                    soft.gamma_multiply(hover),
                    theme::MUTED.lerp_to_gamma(accent, hover),
                )
            };
            ui.painter().rect_filled(rect, 7, fill);
            if focused {
                ui.painter().rect_stroke(
                    rect,
                    7,
                    egui::Stroke::new(1.5, accent),
                    egui::StrokeKind::Inside,
                );
            }
            let icon_rect =
                egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(ACTION_ICON_SIZE));
            svg_icon(uri, bytes, ACTION_ICON_SIZE, tint).paint_at(ui, icon_rect);
        }
        if hovered {
            response.on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            response
        }
    });
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, response.enabled(), label)
    });
    response
}

fn password_visibility_button(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    password_id: egui::Id,
    password_visible: bool,
) -> egui::Response {
    let (uri, bytes, label) = if password_visible {
        ("bytes://icons/eye-off.svg", EYE_OFF_ICON, "Hide password")
    } else {
        ("bytes://icons/eye.svg", EYE_ICON, "Show password")
    };
    let response = ui.interact(
        rect,
        password_visibility_id(password_id),
        egui::Sense::click(),
    );
    let visuals = ui.style().interact_selectable(&response, password_visible);
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(
            rect.shrink(3.0),
            egui::CornerRadius::same(4),
            visuals.weak_bg_fill,
        );
    }
    let icon_rect = egui::Rect::from_center_size(
        rect.center(),
        egui::vec2(PASSWORD_ICON_SIZE, PASSWORD_ICON_SIZE),
    );
    svg_icon(uri, bytes, PASSWORD_ICON_SIZE, visuals.text_color()).paint_at(ui, icon_rect);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    ui.ctx().accesskit_node_builder(response.id, |builder| {
        builder.set_label(label);
        builder.set_toggled(if password_visible {
            egui::accesskit::Toggled::True
        } else {
            egui::accesskit::Toggled::False
        });
    });
    response
}

fn svg_icon(
    uri: &'static str,
    bytes: &'static [u8],
    size: f32,
    tint: egui::Color32,
) -> egui::Image<'static> {
    egui::Image::from_bytes(uri, bytes)
        .fit_to_exact_size(egui::vec2(size, size))
        .tint(tint)
}

fn rebase_editor_enabled_state(
    editor_snapshot: &Account,
    existing_account: Option<&Account>,
) -> Account {
    let Some(existing) = existing_account else {
        return editor_snapshot.clone();
    };
    #[cfg(target_os = "macos")]
    {
        Account {
            enabled: existing.enabled,
            ..editor_snapshot.clone()
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        // Only the email is editable here. Keep connection, authentication and
        // row switch settings from the latest saved account.
        Account {
            username: editor_snapshot.username.clone(),
            ..existing.clone()
        }
    }
}

#[cfg(target_os = "macos")]
fn validate_desktop_shortcut(account: &Account, accounts: &[Account]) -> Result<(), String> {
    if let Some(shortcut) = account.desktop_shortcut {
        shortcut_editor::check_duplicate(shortcut, &account.id, accounts)?;
    }
    Ok(())
}

// Each editor supplies its projected row-switch state. The worker repeats the
// same validation under the mutation gate using only committed enabled states.
fn validate_save_credentials(
    account: &Account,
    accounts: &[Account],
    was_existing: bool,
    has_password_input: bool,
    enabled: impl Fn(&Account) -> bool,
) -> Result<(), &'static str> {
    let previous = accounts.iter().find(|saved| saved.id == account.id);
    let effective_enabled = previous.map_or(account.enabled, &enabled);
    if effective_enabled
        && accounts.iter().any(|other| {
            other.id != account.id
                && enabled(other)
                && other
                    .username
                    .trim()
                    .eq_ignore_ascii_case(account.username.trim())
        })
    {
        return Err("An enabled account with this email already exists");
    }
    let has_saved_password = previous.is_some_and(|saved| saved.has_saved_password);
    if (!was_existing || (effective_enabled && !has_saved_password)) && !has_password_input {
        return Err("Password is required");
    }
    Ok(())
}

// Check the snapshot of the account when the editor opened, both before taking
// the password and once earlier queued edits have finished. A row toggle is
// independent of the draft. Windows also preserves fields its form cannot edit.
fn validate_save_snapshot(
    id: &str,
    original: Option<&Account>,
    accounts: &[Account],
) -> Result<(), &'static str> {
    let mut matches = accounts.iter().filter(|saved| saved.id == id);
    let current = matches.next();
    if id.is_empty() || matches.next().is_some() {
        return Err("This account cannot be identified uniquely");
    }
    match (original, current) {
        (None, None) => Ok(()),
        (Some(_), None) => Err("Account no longer exists"),
        (None, Some(_)) => Err("The account could not be added because it already exists"),
        (Some(original), Some(saved)) => {
            if original.id == id && rebase_editor_enabled_state(original, Some(saved)) == *saved {
                Ok(())
            } else {
                Err("This account changed. Reopen the editor.")
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn editor_remote_pc(account: &Account) -> Result<String, &'static str> {
    if account.remote_pc.trim().is_empty() {
        return Ok(String::new());
    }
    canonical_remote_pc(&account.remote_pc)
        .ok_or("Read a valid Remote PC address from Windows App or clear the device selection.")
}

fn save_edited_account(
    app: &mut AutoLoginApp,
    ctx: &egui::Context,
    account: &Account,
) -> Result<(), String> {
    if let Some(reason) = app.config_mutations_disabled_reason() {
        return Err(reason.to_owned());
    }
    if account.username.trim().is_empty() {
        return Err("Email is required".to_owned());
    }
    validate_save_snapshot(
        &account.id,
        app.account_editor_original.as_deref(),
        &app.config.accounts,
    )?;
    #[cfg(target_os = "macos")]
    {
        validate_desktop_shortcut(account, &app.config.accounts)?;
        let previous = app
            .config
            .accounts
            .iter()
            .find(|other| other.id == account.id);
        if let Some(shortcut) = account
            .desktop_shortcut
            .filter(|shortcut| previous.and_then(|other| other.desktop_shortcut) != Some(*shortcut))
        {
            crate::macos_shortcuts::check_available(shortcut).map_err(|error| error.to_string())?;
        }
    }
    #[cfg(target_os = "macos")]
    let remote_pc = editor_remote_pc(account)?;
    validate_save_credentials(
        account,
        &app.config.accounts,
        app.account_editor_original.is_some(),
        !app.temp_password.is_empty(),
        |saved| projected_account_enabled(app, saved),
    )?;

    let password = if app.temp_password.is_empty() {
        None
    } else {
        Some(std::mem::replace(
            &mut app.temp_password,
            empty_password_buffer(),
        ))
    };
    let sequence = next_account_toggle_sequence(app);
    app.queued_account_transactions
        .push_back(AccountTransactionIntent::Save {
            sequence,
            account: Account {
                #[cfg(target_os = "macos")]
                remote_pc,
                ..account.clone()
            },
            original: app.account_editor_original.clone(),
            password,
        });
    ctx.request_repaint();
    let _ = start_queued_background_account_work(app, ctx, false, false);
    Ok(())
}

struct AccountSaveTransactionState {
    config: AppConfig,
    temp_password: Zeroizing<String>,
    status_message: Option<(String, f64)>,
    recovery_pending: bool,
    refresh_passwords: bool,
}

impl AccountSaveTransactionState {
    fn new(config: AppConfig, password: Option<Zeroizing<String>>) -> Self {
        Self {
            config,
            temp_password: password.unwrap_or_else(empty_password_buffer),
            status_message: None,
            recovery_pending: false,
            refresh_passwords: false,
        }
    }

    fn set_status(&mut self, status: impl Into<String>) {
        self.status_message = Some((status.into(), 3.0));
    }

    fn stop_monitor_for_pending_storage_recovery(&mut self) {
        self.recovery_pending = true;
    }
}

fn save_edited_account_transaction(
    app: &mut AccountSaveTransactionState,
    account: &Account,
    is_existing: bool,
) -> bool {
    let existing_account = app
        .config
        .accounts
        .iter()
        .find(|existing| existing.id == account.id);
    let previous_password_saved = existing_account
        .map(|existing| existing.has_saved_password)
        .unwrap_or(false);

    let mut account = rebase_editor_enabled_state(account, existing_account);
    account.username = account.username.trim().to_string();
    account.has_saved_password = previous_password_saved;

    // Move the sole password allocation into the save transaction. Avoid a
    // second plaintext String and blank the editor immediately; all failure
    // paths then zeroize the moved buffer when this function returns.
    let mut new_password = if app.temp_password.is_empty() {
        None
    } else {
        Some(std::mem::replace(
            &mut app.temp_password,
            empty_password_buffer(),
        ))
    };
    let username_changed = existing_account
        .is_some_and(|existing| existing.username.trim() != account.username.trim());
    let password_changed = new_password.is_some();
    let only_password_changed = password_changed
        && existing_account.is_some_and(|existing| {
            previous_password_saved
                && existing.enabled == account.enabled
                && existing.iphone_authenticator_enabled == account.iphone_authenticator_enabled
                && existing.remote_pc == account.remote_pc
                && existing.vm_target == account.vm_target
                && existing.vm_profile == account.vm_profile
                && existing.vm_device_id == account.vm_device_id
                && existing.desktop_shortcut == account.desktop_shortcut
                && existing.reconnect_locked_vm == account.reconnect_locked_vm
                && existing.move_mouse_in_vm == account.move_mouse_in_vm
                && existing.username.trim() == account.username
                && existing.has_saved_password
        });
    let previous_account = existing_account.cloned();

    if only_password_changed {
        let Some(previous_account) = previous_account.as_ref() else {
            drop(new_password);
            app.set_status("Failed to find current account for password rollback");
            return false;
        };
        let previous_password = match load_password(
            previous_account,
            app.config.settings.use_keyring,
        ) {
            Ok(password) => password,
            Err(_) => {
                drop(new_password);
                app.set_status(
                    "Failed to read the current password for rollback. The password was left unchanged.",
                );
                return false;
            }
        };
        let mut after_account = account.clone();
        after_account.has_saved_password = true;
        let forward_revision_marker = new_account_config_revision_marker();
        let account_journal_started = match begin_account_config_save_journal_with_revision(
            existing_account,
            &after_account,
            app.config.settings.use_keyring,
            &forward_revision_marker,
        ) {
            Ok(()) => true,
            Err(e) => {
                drop(previous_password);
                drop(new_password);
                app.set_status(storage_prepare_failure_status(
                    &e,
                    "The password was left unchanged.",
                    "Failed to prepare password storage update. The password was left unchanged.",
                ));
                return false;
            }
        };
        let password = new_password
            .take()
            .expect("password-only update requires the editor secret");
        let receipt = match write_account_password_owned_with_revision(
            &account,
            password,
            app.config.settings.use_keyring,
            &forward_revision_marker,
        ) {
            Ok(receipt) => receipt,
            Err(_) => {
                let rollback = restore_and_verify_password(
                    previous_account,
                    previous_password.as_str(),
                    app.config.settings.use_keyring,
                    account_journal_started,
                );
                let rollback_status =
                    drop_rollback_secret_before_followup(previous_password, || {
                        finish_password_rollback(
                            previous_account,
                            account_journal_started,
                            rollback,
                        )
                    });
                match rollback_status {
                    PasswordRollbackStatus::ConfirmedClean => {
                        app.set_status("Failed to save password. The previous password was restored and the account was left unchanged.");
                    }
                    PasswordRollbackStatus::ConfirmedRecoveryPending => {
                        app.set_status("Failed to save password. The previous password was restored, but storage cleanup or durability recovery is still pending; restart before changing stored credentials again.");
                        app.stop_monitor_for_pending_storage_recovery();
                    }
                    PasswordRollbackStatus::Unconfirmed => {
                        app.set_status("Password storage reported a failed update, and the previous password could not be verified after rollback. Recovery remains pending; restart before changing stored credentials again.");
                        app.stop_monitor_for_pending_storage_recovery();
                    }
                }
                return false;
            }
        };
        // Neither rollback secret is needed after a successful replacement.
        // Wipe both before stale-backend cleanup can prompt or block.
        let outcome = finish_successful_password_write_after_secret_drop(
            (previous_password, new_password),
            &account.id,
            Some(receipt),
        )
        .expect("password-only success has a write receipt");
        let cleanup_warning = outcome.stale_cleanup_warning;
        let target_durability_warning = outcome.target_durability_warning;
        let fallback_key_cleanup_warning = outcome.fallback_key_cleanup_warning;
        let keep_journal_for_cleanup_retry =
            cleanup_warning.is_some() || target_durability_warning || fallback_key_cleanup_warning;
        let journal_cleared = clear_account_journal_after_terminal_result(
            account_journal_started,
            keep_journal_for_cleanup_retry,
        );
        if let Some(status) = account_saved_status(
            cleanup_warning.as_ref(),
            fallback_key_cleanup_warning,
            target_durability_warning,
            !journal_cleared && !keep_journal_for_cleanup_retry,
        ) {
            app.set_status(status);
        } else {
            app.status_message = None;
        }
        if cleanup_warning.is_some()
            || target_durability_warning
            || fallback_key_cleanup_warning
            || !journal_cleared
        {
            app.stop_monitor_for_pending_storage_recovery();
        } else {
            sync_worker_accounts(app, true);
        }
        return true;
    }

    let needs_previous_password =
        is_existing && previous_password_saved && (password_changed || username_changed);
    let previous_password = if needs_previous_password {
        let Some(existing) = previous_account.as_ref() else {
            drop(new_password);
            app.set_status("Failed to find current account for rollback");
            return false;
        };
        match load_password(existing, app.config.settings.use_keyring) {
            Ok(password) => Some(password),
            Err(_) => {
                drop(new_password);
                app.set_status(
                    "Failed to read the current password for rollback. The account was left unchanged.",
                );
                return false;
            }
        }
    } else {
        None
    };
    let password_write_before_config =
        new_password.is_some() || (username_changed && previous_password.is_some());
    let forward_revision_marker =
        password_write_before_config.then(new_account_config_revision_marker);
    let account_journal_started = if password_write_before_config {
        let mut after_account = account.clone();
        after_account.has_saved_password = true;
        match begin_account_config_save_journal_with_revision(
            previous_account.as_ref(),
            &after_account,
            app.config.settings.use_keyring,
            forward_revision_marker
                .as_deref()
                .expect("password write requires a forward revision marker"),
        ) {
            Ok(()) => true,
            Err(e) => {
                drop(previous_password);
                drop(new_password);
                app.set_status(storage_prepare_failure_status(
                    &e,
                    "The account was left unchanged.",
                    "Failed to prepare account storage update. The account was left unchanged.",
                ));
                return false;
            }
        }
    } else {
        false
    };
    let mut password_write_receipt: Option<PasswordWriteReceipt> = None;
    if let Some(password) = new_password.take() {
        match write_account_password_owned_with_revision(
            &account,
            password,
            app.config.settings.use_keyring,
            forward_revision_marker
                .as_deref()
                .expect("password write requires a forward revision marker"),
        ) {
            Ok(receipt) => password_write_receipt = Some(receipt),
            Err(_) => {
                if is_existing {
                    if let (Some(previous_account), Some(previous_password_value)) =
                        (previous_account.as_ref(), previous_password.as_ref())
                    {
                        let rollback = restore_and_verify_password(
                            previous_account,
                            previous_password_value.as_str(),
                            app.config.settings.use_keyring,
                            account_journal_started,
                        );
                        let rollback_status =
                            drop_rollback_secret_before_followup(previous_password, || {
                                finish_password_rollback(
                                    previous_account,
                                    account_journal_started,
                                    rollback,
                                )
                            });
                        match rollback_status {
                            PasswordRollbackStatus::ConfirmedClean => {
                                app.set_status("Failed to save password. The previous stored state was restored and the account was left unchanged.");
                            }
                            PasswordRollbackStatus::ConfirmedRecoveryPending => {
                                app.set_status("Failed to save password. The previous stored state was restored, but storage cleanup or durability recovery is still pending; restart before changing stored credentials again.");
                                app.stop_monitor_for_pending_storage_recovery();
                            }
                            PasswordRollbackStatus::Unconfirmed => {
                                app.set_status("Password storage reported a failed update, and automatic rollback could not be verified. Recovery remains pending; restart before changing stored credentials again.");
                                app.stop_monitor_for_pending_storage_recovery();
                            }
                        }
                        return false;
                    }
                }

                let rollback_confirmed = delete_account(&account.id).is_ok();
                drop(previous_password);
                if rollback_confirmed {
                    let journal_cleared =
                        clear_account_journal_after_confirmed_rollback(account_journal_started);
                    if journal_cleared {
                        app.set_status("Failed to save password. The previous stored state was restored and the account was left unchanged.");
                    } else {
                        app.set_status("Failed to save password. The previous stored state was restored, but recovery journal cleanup is still pending; restart before changing stored credentials again.");
                        app.stop_monitor_for_pending_storage_recovery();
                    }
                } else {
                    app.set_status("Password storage reported a failed update, and automatic rollback could not be verified. Recovery remains pending; restart before changing stored credentials again.");
                    app.stop_monitor_for_pending_storage_recovery();
                }
                return false;
            }
        }
        account.has_saved_password = true;
    } else if username_changed {
        if let Some(previous_password_value) = previous_password.as_ref() {
            match write_account_password_borrowed_with_revision(
                &account,
                previous_password_value.as_str(),
                app.config.settings.use_keyring,
                forward_revision_marker
                    .as_deref()
                    .expect("password rebind requires a forward revision marker"),
            ) {
                Ok(receipt) => password_write_receipt = Some(receipt),
                Err(_) => {
                    drop(new_password);
                    let Some(previous_account) = previous_account.as_ref() else {
                        drop(previous_password);
                        app.set_status("Failed to update the account email, and the previous account could not be found for rollback. Recovery remains pending; restart before changing stored credentials again.");
                        app.stop_monitor_for_pending_storage_recovery();
                        return false;
                    };
                    let rollback = restore_and_verify_password(
                        previous_account,
                        previous_password_value.as_str(),
                        app.config.settings.use_keyring,
                        account_journal_started,
                    );
                    let rollback_status =
                        drop_rollback_secret_before_followup(previous_password, || {
                            finish_password_rollback(
                                previous_account,
                                account_journal_started,
                                rollback,
                            )
                        });
                    match rollback_status {
                        PasswordRollbackStatus::ConfirmedClean => {
                            app.set_status("Failed to update the account email. The previous password binding was restored and the account was left unchanged.");
                        }
                        PasswordRollbackStatus::ConfirmedRecoveryPending => {
                            app.set_status("Failed to update the account email. The previous password binding was restored, but storage cleanup or durability recovery is still pending; restart before changing stored credentials again.");
                            app.stop_monitor_for_pending_storage_recovery();
                        }
                        PasswordRollbackStatus::Unconfirmed => {
                            app.set_status("Failed to update the account email, and the previous password binding could not be verified after rollback. Recovery remains pending; restart before changing stored credentials again.");
                            app.stop_monitor_for_pending_storage_recovery();
                        }
                    }
                    return false;
                }
            }
            account.has_saved_password = true;
        }
    } else if !is_existing {
        account.has_saved_password = false;
    }
    // The editor allocation was either consumed by the write or was empty.
    drop(new_password);

    let mut next_config = app.config.clone();
    if let Some(pos) = next_config.accounts.iter().position(|a| a.id == account.id) {
        next_config.accounts[pos] = account.clone();
    } else {
        next_config.accounts.push(account.clone());
    }

    let config_durability_warning = match save_config(&next_config) {
        Ok(()) => false,
        Err(e) if config_write_committed(&e) => {
            tracing::warn!(error = %e, "Account config replacement committed, but durability confirmation failed");
            true
        }
        Err(_) => {
            if (password_changed || username_changed) && is_existing {
                if let (Some(previous_account), Some(previous_password_value)) =
                    (previous_account.as_ref(), previous_password.as_ref())
                {
                    let rollback = restore_and_verify_password(
                        previous_account,
                        previous_password_value.as_str(),
                        app.config.settings.use_keyring,
                        account_journal_started,
                    );
                    let rollback_status =
                        drop_rollback_secret_before_followup(previous_password, || {
                            finish_password_rollback(
                                previous_account,
                                account_journal_started,
                                rollback,
                            )
                        });
                    match rollback_status {
                        PasswordRollbackStatus::ConfirmedClean => {
                            app.set_status("Failed to save account changes. The previous stored state was restored and the account was left unchanged.");
                        }
                        PasswordRollbackStatus::ConfirmedRecoveryPending => {
                            app.set_status("Failed to save account changes. The previous stored state was restored, but storage cleanup or durability recovery is still pending; restart before changing stored credentials again.");
                            app.stop_monitor_for_pending_storage_recovery();
                        }
                        PasswordRollbackStatus::Unconfirmed => {
                            app.set_status("Failed to save account changes, and automatic password rollback could not be verified. Recovery remains pending; restart before changing stored credentials again.");
                            app.stop_monitor_for_pending_storage_recovery();
                        }
                    }
                    return false;
                }
            }

            let rollback_confirmed = if password_changed || username_changed {
                delete_account(&account.id).is_ok()
            } else {
                true
            };
            drop(previous_password);
            if rollback_confirmed {
                let journal_cleared =
                    clear_account_journal_after_confirmed_rollback(account_journal_started);
                if journal_cleared {
                    app.set_status("Failed to save account changes. The previous stored state was restored and the account was left unchanged.");
                } else {
                    app.set_status("Failed to save account changes. The previous stored state was restored, but recovery journal cleanup is still pending; restart before changing stored credentials again.");
                    app.stop_monitor_for_pending_storage_recovery();
                }
            } else {
                app.set_status("Failed to save account changes, and automatic password rollback could not be verified. Recovery remains pending; restart before changing stored credentials again.");
                app.stop_monitor_for_pending_storage_recovery();
            }
            return false;
        }
    };
    // Config commit makes rollback plaintext unnecessary. Destroy it before
    // stale-backend cleanup, which may block or display a system prompt.
    let (cleanup_warning, target_durability_warning, fallback_key_cleanup_warning) =
        if let Some(outcome) = finish_successful_password_write_after_secret_drop(
            previous_password,
            &account.id,
            password_write_receipt,
        ) {
            (
                outcome.stale_cleanup_warning,
                outcome.target_durability_warning,
                outcome.fallback_key_cleanup_warning,
            )
        } else {
            (None, false, false)
        };

    {
        let keep_journal_for_cleanup_retry = cleanup_warning.is_some()
            || target_durability_warning
            || fallback_key_cleanup_warning
            || config_durability_warning;
        let journal_cleared = clear_account_journal_after_terminal_result(
            account_journal_started,
            keep_journal_for_cleanup_retry,
        );
        app.config = next_config;
        if let Some(status) = account_saved_status(
            cleanup_warning.as_ref(),
            fallback_key_cleanup_warning,
            target_durability_warning || config_durability_warning,
            !journal_cleared && !keep_journal_for_cleanup_retry,
        ) {
            app.set_status(status);
        } else {
            app.status_message = None;
        }
        if cleanup_warning.is_some()
            || target_durability_warning
            || fallback_key_cleanup_warning
            || config_durability_warning
            || !journal_cleared
        {
            app.stop_monitor_for_pending_storage_recovery();
        } else {
            sync_worker_accounts(app, false);
        }
    }

    true
}

enum PasswordRollbackWrite<R> {
    Verified(R),
    VerifiedRecoveryPending,
    Unconfirmed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PasswordRollbackStatus {
    ConfirmedClean,
    ConfirmedRecoveryPending,
    Unconfirmed,
}

fn restore_and_verify_password(
    account: &Account,
    previous_password: &str,
    use_keyring: bool,
    account_journal_started: bool,
) -> PasswordRollbackWrite<PasswordWriteReceipt> {
    let rollback_marker = account_journal_started.then(new_account_config_rollback_marker);
    restore_and_verify_password_after_journal_with(
        account,
        previous_password,
        use_keyring,
        rollback_marker,
        mark_account_config_rollback_journal,
        write_account_password_borrowed_for_rollback,
        load_password_for_rollback_verification,
    )
}

fn restore_and_verify_password_after_journal_with<M, S, L, R>(
    account: &Account,
    previous_password: &str,
    use_keyring: bool,
    rollback_marker: Option<String>,
    mut mark_rollback_op: M,
    save_op: S,
    load_op: L,
) -> PasswordRollbackWrite<R>
where
    M: FnMut(&Account, bool, &str) -> anyhow::Result<()>,
    S: FnMut(&Account, &str, bool, Option<&str>) -> anyhow::Result<R>,
    L: FnMut(&Account, bool) -> anyhow::Result<(Zeroizing<String>, Option<String>)>,
{
    let account_journal_started = rollback_marker.is_some();
    // Record rollback intent before the compensating write. If this durable
    // transition fails, leave the original transaction for startup recovery
    // and do not mutate password storage underneath its after-state intent.
    let journal_durability_warning = if account_journal_started {
        let Some(marker) = rollback_marker.as_deref() else {
            tracing::warn!(
                "Password rollback was deferred because no verification marker was available"
            );
            return PasswordRollbackWrite::Unconfirmed;
        };
        match mark_rollback_op(account, use_keyring, marker) {
            Ok(()) => false,
            Err(error) if config_write_committed(&error) => {
                tracing::warn!(
                    error = %error,
                    "Password rollback journal replacement committed, but durability confirmation failed"
                );
                true
            }
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    "Password rollback was deferred because its recovery journal could not be advanced to rollback state"
                );
                return PasswordRollbackWrite::Unconfirmed;
            }
        }
    } else {
        false
    };
    let rollback = restore_and_verify_password_with(
        account,
        previous_password,
        use_keyring,
        rollback_marker.as_deref(),
        save_op,
        load_op,
    );
    if journal_durability_warning {
        match rollback {
            PasswordRollbackWrite::Verified(_) => PasswordRollbackWrite::VerifiedRecoveryPending,
            other => other,
        }
    } else {
        rollback
    }
}

fn restore_and_verify_password_with<S, L, R>(
    account: &Account,
    previous_password: &str,
    use_keyring: bool,
    rollback_marker: Option<&str>,
    mut save_op: S,
    mut load_op: L,
) -> PasswordRollbackWrite<R>
where
    S: FnMut(&Account, &str, bool, Option<&str>) -> anyhow::Result<R>,
    L: FnMut(&Account, bool) -> anyhow::Result<(Zeroizing<String>, Option<String>)>,
{
    // A storage API may report an error after committing its write. Always
    // attempt the compensating write, then read the selected backend back and
    // verify the previous value. An ambiguous write remains recovery-pending
    // even when read-back proves that the previous value is active.
    let save_result = save_op(account, previous_password, use_keyring, rollback_marker);
    let verified = load_op(account, use_keyring).is_ok_and(|(loaded, loaded_marker)| {
        loaded.as_bytes() == previous_password.as_bytes()
            && loaded_marker.as_deref() == rollback_marker
    });
    if !verified {
        return PasswordRollbackWrite::Unconfirmed;
    }
    match save_result {
        Ok(receipt) => PasswordRollbackWrite::Verified(receipt),
        Err(_) => PasswordRollbackWrite::VerifiedRecoveryPending,
    }
}

fn drop_rollback_secret_before_followup<S, T>(secret: S, followup: impl FnOnce() -> T) -> T {
    drop(secret);
    followup()
}

fn finish_successful_password_write_after_secret_drop<S>(
    secret: S,
    account_id: &AccountId,
    receipt: Option<PasswordWriteReceipt>,
) -> Option<crate::storage::SaveAccountOutcome> {
    drop_rollback_secret_before_followup(secret, || {
        receipt.map(|receipt| finish_account_password_write(account_id, receipt))
    })
}

fn finish_password_rollback(
    previous_account: &Account,
    account_journal_started: bool,
    rollback: PasswordRollbackWrite<PasswordWriteReceipt>,
) -> PasswordRollbackStatus {
    if matches!(&rollback, PasswordRollbackWrite::Unconfirmed) {
        return PasswordRollbackStatus::Unconfirmed;
    }

    let recovery_pending = match rollback {
        PasswordRollbackWrite::Verified(receipt) => {
            let outcome = finish_account_password_write(&previous_account.id, receipt);
            outcome.stale_cleanup_warning.is_some()
                || outcome.target_durability_warning
                || outcome.fallback_key_cleanup_warning
        }
        PasswordRollbackWrite::VerifiedRecoveryPending => true,
        PasswordRollbackWrite::Unconfirmed => unreachable!("unconfirmed rollback returned above"),
    };

    if recovery_pending {
        return PasswordRollbackStatus::ConfirmedRecoveryPending;
    }

    if clear_account_journal_after_confirmed_rollback(account_journal_started) {
        PasswordRollbackStatus::ConfirmedClean
    } else {
        PasswordRollbackStatus::ConfirmedRecoveryPending
    }
}

fn clear_account_journal_after_confirmed_rollback(started: bool) -> bool {
    if !started {
        return true;
    }
    match clear_pending_storage_operation() {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!(
                error = %e,
                "Confirmed password rollback completed, but recovery journal cleanup failed"
            );
            false
        }
    }
}

fn enabled_account_conflicts_with_candidate(existing: &Account, candidate_email: &str) -> bool {
    existing.enabled
        && existing
            .username
            .trim()
            .eq_ignore_ascii_case(candidate_email.trim())
}

fn account_saved_status(
    cleanup_warning: Option<&StaleBackendCleanupWarning>,
    fallback_key_cleanup_warning: bool,
    durability_warning: bool,
    journal_cleanup_warning: bool,
) -> Option<String> {
    let mut status = cleanup_warning.map(|warning| {
        format!(
            "Account saved. Password was written to {}, but old {} cleanup is still pending and will retry on next launch. Stored credential changes are blocked until recovery completes.",
            warning.saved_backend.label(),
            warning.stale_backend.label()
        )
    });
    if fallback_key_cleanup_warning {
        status
            .get_or_insert_with(|| "Account saved.".to_string())
            .push_str(" Old fallback encryption-key cleanup is still pending and will retry; no password data was rolled back.");
    }
    if durability_warning {
        status
            .get_or_insert_with(|| "Account saved.".to_string())
            .push_str(" Disk durability could not be confirmed; the committed state will be checked on next launch.");
    }
    if journal_cleanup_warning {
        status
            .get_or_insert_with(|| "Account saved.".to_string())
            .push_str(
                " Recovery journal cleanup is still pending; restart before changing stored credentials again.",
            );
    }
    status
}

fn clear_account_journal_after_terminal_result(
    started: bool,
    keep_for_cleanup_retry: bool,
) -> bool {
    clear_account_journal_after_terminal_result_with(
        started,
        keep_for_cleanup_retry,
        clear_pending_storage_operation,
    )
}

fn clear_account_journal_after_terminal_result_with<C>(
    started: bool,
    keep_for_cleanup_retry: bool,
    mut clear_journal_op: C,
) -> bool
where
    C: FnMut() -> anyhow::Result<()>,
{
    if !started {
        return true;
    }
    if keep_for_cleanup_retry {
        tracing::warn!(
            "Keeping pending account storage operation journal so stale password cleanup can retry"
        );
        return false;
    }
    if let Err(e) = clear_journal_op() {
        tracing::warn!(
            error = %e,
            "Failed to clear pending account storage operation journal after terminal result"
        );
        return false;
    }
    true
}

fn sync_worker_accounts(app: &mut AccountSaveTransactionState, refresh_passwords: bool) {
    app.refresh_passwords |= refresh_passwords;
}

#[cfg(test)]
mod tests {
    use super::enabled_account_conflicts_with_candidate;
    use super::{
        account_control_availability, account_deletion_status, account_editor_field_label,
        account_editor_input_scope, account_saved_status, account_updated_status,
        append_password_input, clear_account_journal_after_terminal_result_with,
        delete_account_transaction, drop_rollback_secret_before_followup,
        eager_account_toggle_validation_error, empty_password_buffer,
        finish_successful_password_write_after_secret_drop, forget_password_editor_state,
        password_editor_cursor_x, password_editor_display, password_editor_id,
        password_editor_regions, password_visibility_button, password_visibility_id,
        poll_background_account_toggle_with, pop_password_char, projected_enabled_email_conflict,
        rebase_editor_enabled_state, record_queued_account_toggle_intent,
        request_background_account_toggle, restore_and_verify_password_after_journal_with,
        restore_and_verify_password_with, run_account_toggle_batch, run_account_toggle_job,
        scrub_password_event_copies, secure_password_editor,
        start_queued_background_account_toggle_with_spawner, submit_account_toggle_worker,
        suppress_password_clipboard_output, toggle_account_transaction,
        validate_authoritative_account_toggle, AccountToggleBatchResult, AccountToggleCompletion,
        AccountToggleIntent, AccountToggleJobResult, AccountTransactionIntent,
        PasswordRollbackWrite, PendingAccountToggle, ToggleAccountOutcome,
        ACCOUNT_EDITOR_CONTROL_HEIGHT, ACCOUNT_EDITOR_FIELD_WIDTH, ACCOUNT_EDITOR_LABEL_WIDTH,
        ACCOUNT_EDITOR_TOGGLE_WIDTH, ACCOUNT_TOGGLE_JOB_DISCONNECTED_REASON,
    };
    use crate::app::{AutoLoginApp, CONFIG_MUTATION_RECOVERY_REASON};
    use crate::background::{WorkerCommand, WorkerInvalidator};
    use crate::models::{Account, AppConfig, Tab};
    use crate::storage::{
        committed_config_write_test_error, PasswordStorageBackend, StaleBackendCleanupWarning,
    };
    use eframe::egui;
    use std::cell::{Cell, RefCell};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc::{channel, sync_channel, TryRecvError};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use tokio::sync::mpsc::channel as tokio_channel;

    #[test]
    fn account_initials_use_the_next_word_or_the_second_character() {
        for (email, expected) in [
            ("obrien@example.test", "OB"),
            ("olivia.brooks@example.test", "OB"),
            ("amy--rose_lee@example.test", "AR"),
            (" élise@example.test ", "ÉL"),
            ("o@example.test", "O"),
            ("@example.test", ""),
        ] {
            assert_eq!(super::account_initials(email), expected);
        }
    }

    fn account_test_app(config: AppConfig) -> AutoLoginApp {
        account_test_app_with_mode(config, false)
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn keyboard_focus_order_in_account_views() {
        use egui::accesskit::Role::{Button, CheckBox, ComboBox, PasswordInput, TextInput};

        for page in ["accounts", "editor", "delete"] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            crate::ui::theme::apply(&ctx);
            let mut draft = Account::new("one@example.test");
            let mut app = account_test_app(AppConfig {
                accounts: vec![draft.clone(), Account::new("two@example.test")],
                ..Default::default()
            });
            if page == "delete" {
                app.confirm_delete_account = Some(draft.id.clone());
            }
            let mut render = |events| {
                let input = egui::RawInput {
                    events,
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(552.0, 700.0),
                    )),
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| match page {
                    "editor" => {
                        super::account_editor_contents(ui, &mut app, &mut draft, true);
                    }
                    "delete" => super::show_delete_confirmation(ui, &mut app, &mut None),
                    _ => {
                        super::show(ui, &mut app);
                    }
                })
            };
            render(vec![]);
            render(vec![]);
            let order: &[_] = match page {
                "accounts" => &[
                    (Button, "Add Account"),
                    (CheckBox, "Enable account one@example.test"),
                    (Button, "Open desktop"),
                    (Button, "Copy email"),
                    (Button, "Edit account"),
                    (Button, "Delete account"),
                    (CheckBox, "Enable account two@example.test"),
                    (Button, "Open desktop"),
                    (Button, "Copy email"),
                    (Button, "Edit account"),
                    (Button, "Delete account"),
                ],
                "editor" => &[
                    (TextInput, "one@example.test"),
                    (PasswordInput, "Password"),
                    (Button, "Show password"),
                    (Button, "About VM device"),
                    (ComboBox, "Choose device…"),
                    (Button, "Record Shortcut"),
                    (CheckBox, "Use iPhone"),
                    (Button, "About Use iPhone"),
                    (Button, "Save"),
                    (Button, "Cancel"),
                ],
                "delete" => &[
                    (Button, "Close dialog"),
                    (Button, "Delete"),
                    (Button, "Cancel"),
                ],
                _ => unreachable!(),
            };
            for (step, &(role, text)) in order.iter().chain(order).enumerate() {
                render(vec![egui::Event::Key {
                    key: egui::Key::Tab,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }]);
                let tree = render(vec![]).platform_output.accesskit_update.unwrap();
                let (_, node) = tree
                    .nodes
                    .iter()
                    .find(|(id, _)| *id == tree.focus)
                    .unwrap_or_else(|| panic!("Missing focused control in {page} at step {step}"));
                assert_eq!(
                    (node.role(), node.label().or(node.value())),
                    (role, Some(text)),
                    "Unexpected focus in {page} at step {step}"
                );
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn clicking_copy_releases_keyboard_focus_from_delete() {
        use super::AccountActionIcon;
        let ctx = egui::Context::default();
        crate::ui::theme::apply(&ctx);
        let render = |events| {
            let mut copy = None;
            let mut delete = None;
            let _ = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.horizontal(|ui| {
                        copy = Some(super::account_action_button(
                            ui,
                            AccountActionIcon::CopyEmail,
                            true,
                        ));
                        delete = Some(super::account_action_button(
                            ui,
                            AccountActionIcon::Delete,
                            true,
                        ));
                    });
                },
            );
            (copy.unwrap(), delete.unwrap())
        };
        let (copy, delete) = render(vec![]);
        delete.request_focus();
        assert!(render(vec![]).1.has_focus());
        let (copy, delete) = render(click(copy.rect.center()));
        assert!(copy.clicked());
        assert!(!delete.has_focus());
        let space = egui::Event::Key {
            key: egui::Key::Space,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        assert!(!render(vec![space]).1.clicked());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn arrow_keys_reach_account_switches_beyond_the_visible_rows() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::ui::theme::apply(&ctx);
        let mut app = account_test_app(AppConfig {
            accounts: (1..=7)
                .map(|n| Account::new(&format!("row{n}@example.test")))
                .collect(),
            ..Default::default()
        });
        let mut render = |key: Option<egui::Key>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(552.0, 420.0),
                )),
                events: key
                    .into_iter()
                    .map(|key| egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    })
                    .collect(),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                super::show(ui, &mut app);
            })
        };
        render(None);
        render(Some(egui::Key::Tab)); // Add Account
        render(Some(egui::Key::Tab)); // first row's switch
        for (key, row) in (2..=7)
            .map(|row| (egui::Key::ArrowDown, row))
            .chain((1..7).rev().map(|row| (egui::Key::ArrowUp, row)))
        {
            render(Some(key));
            let tree = render(None).platform_output.accesskit_update.unwrap();
            let (_, focused) = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
            assert_eq!(
                focused.label().unwrap(),
                format!("Enable account row{row}@example.test")
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn email_deletion_uses_scalar_and_word_boundaries() {
        use egui::{text::CCursor, text_selection::CCursorRange, Key, Modifiers};

        let address = "one.two+work@example.test";
        let cases = [
            (
                address,
                25,
                25,
                Key::Backspace,
                Modifiers::ALT,
                "one.two+work@example.",
            ),
            (
                address,
                25,
                25,
                Key::W,
                Modifiers::CTRL,
                "one.two+work@example.",
            ),
            (
                address,
                13,
                13,
                Key::Delete,
                Modifiers::ALT,
                "one.two+work@.test",
            ),
            (address, 13, 13, Key::U, Modifiers::CTRL, "example.test"),
            (address, 13, 13, Key::K, Modifiers::CTRL, "one.two+work@"),
            ("Ju\u{308}", 3, 3, Key::Backspace, Modifiers::NONE, "Ju"),
            ("Ju\u{308}", 3, 3, Key::H, Modifiers::CTRL, "Ju"),
            ("abcdef", 1, 4, Key::H, Modifiers::CTRL, "abcef"),
            ("abcdef", 3, 3, Key::D, Modifiers::CTRL, "abcdef"),
            ("abcdef", 3, 3, Key::T, Modifiers::CTRL, "abcdef"),
            ("abcdef", 1, 4, Key::Backspace, Modifiers::MAC_CMD, "ef"),
            ("x🔐y", 1, 1, Key::Delete, Modifiers::NONE, "xy"),
            (
                address,
                4,
                7,
                Key::Backspace,
                Modifiers::ALT,
                "one.+work@example.test",
            ),
        ];
        for (before, from, to, key, modifiers, expected) in cases {
            let ctx = egui::Context::default();
            let mut draft = Account::new(before);
            let mut app = account_test_app(AppConfig::default());
            let mut frame = |key: Option<(Key, Modifiers)>| {
                let events = key
                    .into_iter()
                    .map(|(key, modifiers)| egui::Event::Key {
                        key,
                        modifiers,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                    })
                    .collect();
                let _ = ctx.run_ui(
                    egui::RawInput {
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        super::account_editor_contents(ui, &mut app, &mut draft, false);
                    },
                );
            };
            frame(None);
            frame(Some((Key::Tab, Modifiers::NONE)));
            let field = ctx.memory(|m| m.focused()).unwrap();
            let mut state = egui::text_edit::TextEditState::load(&ctx, field).unwrap();
            state.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(from),
                CCursor::new(to),
            )));
            state.store(&ctx, field);
            frame(Some((key, modifiers)));
            assert_eq!(draft.username, expected, "{key:?}, {modifiers:?}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn secondary_and_middle_drags_select_editable_email() {
        let ctx = egui::Context::default();
        let mut email = "one@example.test".to_owned();
        let mut frame = |events, index, modifiers| {
            let mut point = egui::Pos2::ZERO;
            let mut selected = 0..0;
            let _ = ctx.run_ui(
                egui::RawInput {
                    events,
                    modifiers,
                    ..Default::default()
                },
                |ui| {
                    let output = egui::TextEdit::singleline(&mut email).show(ui);
                    point = output.galley_pos
                        + output
                            .galley
                            .pos_from_cursor(egui::text::CCursor::new(index))
                            .center()
                            .to_vec2();
                    if let Some(range) = output.cursor_range {
                        selected = range.as_sorted_char_range();
                    }
                },
            );
            (point, selected)
        };
        let none = egui::Modifiers::NONE;
        let shift = egui::Modifiers::SHIFT;
        let from = frame(vec![], 2, none).0;
        let to = frame(vec![], 6, none).0;
        let before = frame(vec![], 1, none).0;
        for button in [egui::PointerButton::Secondary, egui::PointerButton::Middle] {
            let press = |pos, pressed, modifiers| egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers,
            };
            frame(
                vec![egui::Event::PointerMoved(from), press(from, true, none)],
                0,
                none,
            );
            frame(vec![], 0, none);
            assert_eq!(frame(vec![], 0, none).1, 2..2);
            frame(vec![egui::Event::PointerMoved(to)], 0, none);
            assert_eq!(frame(vec![press(to, false, none)], 0, none).1, 2..6);
            frame(
                vec![
                    egui::Event::PointerMoved(before),
                    press(before, true, shift),
                ],
                0,
                shift,
            );
            assert_eq!(frame(vec![press(before, false, shift)], 0, shift).1, 1..2);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn single_line_email_cursor_macos_key_bindings() {
        use egui::{text::CCursor, text_selection::CCursorRange, Key, Modifiers};
        let ctx = egui::Context::default();
        let _ = ctx.run_ui(Default::default(), |ui| {
            let line = ui.painter().layout_no_wrap(
                "abcdef".to_owned(),
                egui::FontId::default(),
                egui::Color32::BLACK,
            );
            for (key, modifiers, anchor, cursor, expected) in [
                (Key::Home, Modifiers::NONE, 3, 3, 0..0),
                (Key::End, Modifiers::SHIFT, 3, 3, 3..6),
                (Key::ArrowUp, Modifiers::NONE, 3, 3, 0..0),
                (Key::ArrowDown, Modifiers::SHIFT, 3, 3, 3..6),
                (Key::ArrowRight, Modifiers::CTRL, 1, 4, 4..4),
                (Key::A, Modifiers::CTRL, 3, 3, 0..0),
                (Key::E, Modifiers::CTRL, 3, 3, 6..6),
            ] {
                let mut selection = CCursorRange::two(CCursor::new(anchor), CCursor::new(cursor));
                assert!(selection.on_key_press(
                    egui::os::OperatingSystem::Mac,
                    &line,
                    &modifiers,
                    key
                ));
                assert_eq!(selection.as_sorted_char_range(), expected, "{key:?}");
            }
        });
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn keyboard_save_retains_focus_when_the_validation_row_is_already_visible() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut app = account_test_app(AppConfig::default());
        let mut draft = Account::new("");
        let feedback = password_editor_id(&draft.id).with("validation");
        let mut render = |key: Option<egui::Key>| {
            let input = egui::RawInput {
                events: key
                    .into_iter()
                    .map(|key| egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    })
                    .collect(),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                assert!(!super::account_editor_contents(
                    ui, &mut app, &mut draft, false
                ));
            })
            .platform_output
            .accesskit_update
            .unwrap()
        };
        render(None);
        render(None);
        let save_has_focus = |tree: &egui::accesskit::TreeUpdate| {
            tree.nodes
                .iter()
                .any(|(id, node)| *id == tree.focus && node.label() == Some("Save"))
        };
        for has_validation_row in [false, true] {
            for _ in 0..16 {
                render(Some(egui::Key::Tab));
                if save_has_focus(&render(None)) {
                    break;
                }
            }
            assert!(save_has_focus(&render(None)));
            render(Some(egui::Key::Enter));
            assert_eq!(save_has_focus(&render(None)), has_validation_row);
            assert_eq!(
                ctx.data(|data| data.get_temp::<String>(feedback))
                    .as_deref(),
                Some("Email is required")
            );
        }
    }

    fn visible_text_rects(frame: &egui::FullOutput, text: &str) -> Vec<egui::Rect> {
        frame
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(label) if label.galley.text() == text => {
                    let rect = label.visual_bounding_rect();
                    shape.clip_rect.contains_rect(rect).then_some(rect)
                }
                _ => None,
            })
            .collect()
    }

    fn click(pos: egui::Pos2) -> Vec<egui::Event> {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        vec![egui::Event::PointerMoved(pos), button(true), button(false)]
    }

    #[test]
    fn ambiguous_and_empty_account_ids_cannot_remove_or_toggle_a_row() {
        for (id, message) in [
            ("duplicate", "This account cannot be identified uniquely"),
            ("", "Missing account ID"),
        ] {
            let mut config = config_with_account(true);
            config.accounts[0].id = id.into();
            let mut second = Account::new("second@example.test");
            second.id = id.into();
            second.enabled = false;
            config.accounts.push(second);

            let mut app = account_test_app(config.clone());
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut render = || {
                ctx.run_ui(Default::default(), |ui| {
                    super::show(ui, &mut app);
                })
            };
            render();
            let table = render().platform_output.accesskit_update.unwrap();
            for row in &config.accounts {
                let label = format!("Enable account {}", row.username);
                let (_, switch) = table
                    .nodes
                    .iter()
                    .find(|(_, node)| node.label() == Some(label.as_str()))
                    .unwrap();
                assert_eq!(
                    switch.toggled(),
                    Some(egui::accesskit::Toggled::from(row.enabled))
                );
            }
            app.confirm_delete_account = Some(id.into());
            let mut deletion = None;
            let _ = egui::Context::default().run_ui(Default::default(), |ui| {
                super::show_delete_confirmation(ui, &mut app, &mut deletion);
            });
            assert!(deletion.is_none() && app.confirm_delete_account.is_none());
            assert_eq!(app.status_message.as_ref().unwrap().0, message);
            let error = delete_account_transaction(
                &config,
                id,
                |_, _| panic!("unexpected journal preparation"),
                |_, _| panic!("unexpected journal commit"),
                |_| panic!("unexpected password removal"),
                |_| panic!("unexpected settings write"),
                || panic!("unexpected journal cleanup"),
            )
            .unwrap_err();
            assert_eq!(error, message);
            for enabled in [true, false] {
                let result = run_account_toggle_batch(
                    config.clone(),
                    vec![AccountToggleIntent {
                        account_id: id.into(),
                        sequence: 1,
                        enabled,
                    }],
                    channel().1,
                    Duration::ZERO,
                    Duration::ZERO,
                    |_, _, _| panic!("a toggle requires exactly one matching row"),
                );
                assert_eq!(result.status.as_deref(), Some(message));
                assert!(!result.applied);
                assert_eq!(result.config, config);
            }
        }
    }

    #[test]
    fn delete_confirmation_only_requests_the_selected_account_on_explicit_delete() {
        let selected = Account::new("selected@example.test");
        let mut app = account_test_app(AppConfig {
            accounts: vec![Account::new("other@example.test"), selected.clone()],
            ..Default::default()
        });
        for (action, blocked) in [
            ("Cancel", false),
            ("Close dialog", false),
            ("Backdrop", false),
            ("Escape", false),
            ("Delete", true),
            ("Delete", false),
        ] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            crate::ui::theme::apply(&ctx);
            ctx.global_style_mut(|style| style.animation_time = 0.0);
            app.confirm_delete_account = Some(selected.id.clone());
            app.set_settings_changes_blocked_reason(blocked.then(|| "Storage recovery".into()));
            let mut render = |events| {
                let mut intent = None;
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(crate::app::MIN_MAIN_WINDOW_WIDTH, 268.0),
                    )),
                    events,
                    ..Default::default()
                };
                let frame = ctx.run_ui(input, |ui| {
                    assert!(!ui.button("Background action").clicked());
                    super::show_delete_confirmation(ui, &mut app, &mut intent);
                });
                (frame, intent)
            };
            render(vec![]); // Allow the modal to measure itself before targeting buttons.
            let (frame, _) = render(vec![]);
            let events = match action {
                "Escape" => vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                "Backdrop" => click(visible_text_rects(&frame, "Background action")[0].center()),
                label => {
                    let tree = frame.platform_output.accesskit_update.as_ref().unwrap();
                    let bounds = tree
                        .nodes
                        .iter()
                        .find(|(_, node)| node.label() == Some(label))
                        .and_then(|(_, node)| node.bounds())
                        .unwrap();
                    click(egui::pos2(
                        (bounds.x0 + bounds.width() / 2.0) as f32,
                        (bounds.y0 + bounds.height() / 2.0) as f32,
                    ))
                }
            };
            let (_, intent) = render(events);
            assert_eq!(
                intent.as_ref(),
                (action == "Delete" && !blocked).then_some(&selected.id)
            );
            if action != "Delete" || blocked {
                assert_eq!(
                    app.confirm_delete_account.as_ref(),
                    blocked.then_some(&selected.id)
                );
            }
        }
    }

    #[test]
    fn delete_confirmation_handles_escape_with_and_without_button_focus() {
        use egui::{Event, Key, Modifiers};
        let account = Account::new("selected@example.test");
        let mut app = account_test_app(AppConfig {
            accounts: vec![account.clone()],
            ..Default::default()
        });
        for focus_button in [false, true] {
            for (modifiers, dismiss) in [
                (Modifiers::NONE, true),
                (Modifiers::SHIFT, true),
                (Modifiers::ALT, true),
                (Modifiers::SHIFT | Modifiers::ALT, true),
                (Modifiers::CTRL, false),
                (Modifiers::MAC_CMD | Modifiers::COMMAND, false),
            ] {
                app.confirm_delete_account = Some(account.id.clone());
                let ctx = egui::Context::default();
                let mut draw = |events, modifiers| {
                    let mut deletion = None;
                    let _ = ctx.run_ui(
                        egui::RawInput {
                            events,
                            modifiers,
                            ..Default::default()
                        },
                        |ui| {
                            super::show_delete_confirmation(ui, &mut app, &mut deletion);
                        },
                    );
                    assert!(deletion.is_none());
                };
                let key = |key, modifiers| Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                };
                draw(vec![], Modifiers::NONE);
                draw(vec![], Modifiers::NONE);
                if focus_button {
                    draw(vec![key(Key::Tab, Modifiers::NONE)], Modifiers::NONE);
                }
                assert_eq!(ctx.memory(|m| m.focused().is_some()), focus_button);
                draw(vec![key(Key::Escape, modifiers)], modifiers);
                assert_eq!(
                    app.confirm_delete_account.is_none(),
                    dismiss,
                    "{modifiers:?}, focus {focus_button}"
                );
            }
        }
    }

    #[test]
    fn delete_confirmation_backdrop_requires_a_short_stationary_click() {
        let account = Account::new("selected@example.test");
        let mut app = account_test_app(AppConfig {
            accounts: vec![account.clone()],
            ..Default::default()
        });
        app.confirm_delete_account = Some(account.id);
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::ui::theme::apply(&ctx);
        ctx.global_style_mut(|style| style.animation_time = 0.0);
        let mut draw = |time, events, expect_open| {
            let mut deletion = None;
            let frame = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(540.0, 268.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| super::show_delete_confirmation(ui, &mut app, &mut deletion),
            );
            assert!(deletion.is_none());
            assert_eq!(
                app.confirm_delete_account.is_some(),
                expect_open,
                "at {time}s"
            );
            frame
        };
        let backdrop = egui::pos2(12.0, 12.0);
        let button = |pressed| egui::Event::PointerButton {
            pos: backdrop,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        draw(0.0, vec![], true);
        let frame = draw(0.05, vec![], true);
        let tree = frame.platform_output.accesskit_update.unwrap();
        for name in ["Close dialog", "Cancel", "Delete"] {
            let (_, node) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some(name))
                .unwrap();
            let rect = node.bounds().unwrap();
            let outside = egui::pos2((rect.x0 + rect.x1) as f32 / 2.0, rect.y0 as f32 - 1.0);
            draw(0.09, click(outside), true);
        }
        let moved = egui::Event::PointerMoved;
        draw(0.1, vec![moved(backdrop), button(true)], true);
        draw(1.0, vec![button(false)], true);
        draw(1.1, vec![button(true)], true);
        draw(1.2, vec![moved(backdrop + egui::vec2(8.0, 0.0))], true);
        draw(1.3, vec![moved(backdrop), button(false)], true);
        draw(1.5, click(backdrop), false);
    }

    #[test]
    fn dragging_across_two_email_rows_copies_both() {
        let ctx = egui::Context::default();
        crate::ui::theme::apply(&ctx);
        let first = "first@example.test";
        let second = "second@example.test";
        let flag = "a🇵🇱b@example.test";
        let height = std::cell::Cell::new(280.0);
        let mut app = account_test_app(AppConfig {
            accounts: vec![
                Account::new(first),
                Account::new(second),
                Account::new(flag),
            ],
            ..Default::default()
        });
        let mut draw = |time, events: Vec<egui::Event>| {
            let modifiers = events
                .iter()
                .rev()
                .find_map(|event| match event {
                    egui::Event::Key { modifiers, .. }
                    | egui::Event::PointerButton { modifiers, .. } => Some(*modifiers),
                    _ => None,
                })
                .unwrap_or_default();
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(540.0, height.get()),
                    )),
                    time: Some(time),
                    modifiers,
                    events,
                    ..Default::default()
                },
                |ui| {
                    super::show(ui, &mut app);
                },
            )
        };
        let layout = draw(0.0, vec![]);
        let top = visible_text_rects(&layout, first)[0];
        let bottom = visible_text_rects(&layout, second)[0];
        let from = egui::pos2(top.min.x + 0.5, top.center().y);
        let to = egui::pos2(bottom.max.x - 0.5, bottom.center().y);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let _ = draw(
            0.1,
            vec![egui::Event::PointerMoved(from), button(from, true)],
        );
        let _ = draw(0.2, vec![egui::Event::PointerMoved(top.right_center())]);
        let _ = draw(0.3, vec![egui::Event::PointerMoved(to)]);
        let _ = draw(0.4, vec![button(to, false)]);
        let copied = draw(0.5, vec![egui::Event::Copy]).platform_output.commands;
        assert!(copied.iter().any(|cmd| matches!(cmd, egui::OutputCommand::CopyText(text) if text.contains(first) && text.contains(second))), "{copied:?}");
        let escape = || egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let _ = draw(0.6, vec![escape()]);
        let copied = draw(0.7, vec![egui::Event::Copy]).platform_output.commands;
        assert!(!copied
            .iter()
            .any(|cmd| matches!(cmd, egui::OutputCommand::CopyText(_))));
        let _ = draw(
            1.5,
            vec![egui::Event::PointerMoved(from), button(from, true)],
        );
        let _ = draw(1.6, vec![button(from, false)]);
        for (time, event) in [(1.7, egui::Event::Copy), (1.8, egui::Event::Cut)] {
            let commands = draw(time, vec![event]).platform_output.commands;
            assert!(commands
                .iter()
                .any(|cmd| matches!(cmd, egui::OutputCommand::CopyText(text) if text == first)));
        }
        let at = |name: &str, index| {
            let label = layout
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(label) if label.galley.text() == name => Some(label),
                    _ => None,
                })
                .unwrap();
            label.pos
                + label
                    .galley
                    .pos_from_cursor(egui::text::CCursor::new(index))
                    .center()
                    .to_vec2()
        };
        let domain = at(first, 9);
        let _ = draw(3.0, vec![egui::Event::PointerMoved(domain)]);
        for (time, expected) in [(3.05, first), (3.15, "example"), (3.25, first)] {
            let _ = draw(time, vec![button(domain, true)]);
            let _ = draw(time + 0.02, vec![button(domain, false)]);
            let commands = draw(time + 0.04, vec![egui::Event::Copy])
                .platform_output
                .commands;
            assert!(
                commands.iter().any(
                    |cmd| matches!(cmd, egui::OutputCommand::CopyText(text) if text == expected)
                ),
                "{commands:?}"
            );
        }
        let mut time = 5.0;
        let mut frame = |events| {
            time += 0.5;
            draw(time, events)
        };
        let copied_text = |output: egui::FullOutput| {
            output
                .platform_output
                .commands
                .into_iter()
                .find_map(|cmd| match cmd {
                    egui::OutputCommand::CopyText(text) => Some(text),
                    _ => None,
                })
        };
        // The viewport can lose one end of a selection when the table scrolls
        // or its window shrinks. Bringing the rows back does not reselect them.
        for start in [from, to] {
            frame(vec![egui::Event::PointerMoved(start), button(start, true)]);
            frame(vec![egui::Event::PointerMoved(to), button(to, false)]);
            assert!(copied_text(frame(vec![egui::Event::Copy])).is_some());
            height.set(bottom.top() - 4.0);
            frame(vec![]);
            frame(vec![]);
            height.set(280.0);
            frame(vec![]);
            assert_eq!(copied_text(frame(vec![egui::Event::Copy])), None);
        }
        for kind in [egui::PointerButton::Secondary, egui::PointerButton::Middle] {
            let press = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: kind,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let start = at(first, 2);
            let end = at(second, 6);
            frame(vec![egui::Event::PointerMoved(start), press(start, true)]);
            frame(vec![egui::Event::PointerMoved(end)]);
            frame(vec![press(end, false)]);
            assert_eq!(
                copied_text(frame(vec![egui::Event::Copy])).as_deref(),
                Some("rst@example.test\n\nsecond")
            );
            frame(vec![escape()]);
        }
        let outside = egui::pos2(539.0, 279.0);
        for kind in [
            egui::PointerButton::Primary,
            egui::PointerButton::Secondary,
            egui::PointerButton::Middle,
        ] {
            frame(vec![egui::Event::PointerMoved(from), button(from, true)]);
            frame(vec![egui::Event::PointerMoved(to)]);
            frame(vec![button(to, false)]);
            assert!(copied_text(frame(vec![egui::Event::Copy])).is_some());
            let press = |pressed| egui::Event::PointerButton {
                pos: outside,
                button: kind,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(vec![egui::Event::PointerMoved(outside), press(true)]);
            assert!(copied_text(frame(vec![egui::Event::Copy])).is_none());
            frame(vec![press(false)]);
        }
        for (start, end, expected) in [
            (at(flag, 1), at(flag, 2), "🇵"),
            (at(flag, 2), at(flag, 1), "🇵"),
            (at(second, 15), at(flag, 2), "test\n\na🇵"),
            (at(flag, 2), at(second, 15), "test\n\na🇵"),
        ] {
            frame(vec![escape()]);
            frame(vec![egui::Event::PointerMoved(start)]);
            frame(vec![button(start, true)]);
            frame(vec![egui::Event::PointerMoved(end)]);
            frame(vec![button(end, false)]);
            let copied = frame(vec![egui::Event::Copy]).platform_output.commands;
            assert!(
                copied.iter().any(
                    |cmd| matches!(cmd, egui::OutputCommand::CopyText(text) if text == expected)
                ),
                "{copied:?}"
            );
        }
        let select_word = egui::Modifiers::ALT | egui::Modifiers::SHIFT;
        for (key, expected) in [
            (egui::Key::ArrowRight, "mple"),
            (egui::Key::ArrowLeft, "exa"),
        ] {
            frame(vec![escape()]);
            frame(vec![egui::Event::PointerMoved(domain)]);
            frame(vec![button(domain, true)]);
            frame(vec![button(domain, false)]);
            frame(vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: select_word,
            }]);
            let copied = frame(vec![egui::Event::Copy]).platform_output.commands;
            assert!(
                copied.iter().any(
                    |cmd| matches!(cmd, egui::OutputCommand::CopyText(text) if text == expected)
                ),
                "{copied:?}"
            );
        }
        // Start with a caret or a selection inside just one row. A later
        // Shift-click in a different label keeps the original press as anchor.
        for (start, end, destination, expected) in [
            (
                at(first, 2),
                at(first, 2),
                at(second, 6),
                "rst@example.test\n\nsecond",
            ),
            (
                at(first, 5),
                at(first, 2),
                at(second, 6),
                "@example.test\n\nsecond",
            ),
            (
                at(second, 6),
                at(second, 10),
                at(first, 2),
                "rst@example.test\n\nsecond",
            ),
        ] {
            frame(vec![escape()]);
            frame(vec![egui::Event::PointerMoved(start)]);
            frame(vec![button(start, true)]);
            if start != end {
                frame(vec![egui::Event::PointerMoved(end)]);
            }
            frame(vec![button(end, false)]);
            frame(vec![egui::Event::PointerMoved(destination)]);
            for pressed in [true, false] {
                frame(vec![
                    egui::Event::PointerMoved(destination),
                    egui::Event::PointerButton {
                        pos: destination,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::SHIFT,
                    },
                ]);
            }
            let commands = frame(vec![egui::Event::Copy]).platform_output.commands;
            assert!(
                commands.iter().any(
                    |cmd| matches!(cmd, egui::OutputCommand::CopyText(text) if text == expected)
                ),
                "{commands:?}"
            );
        }
        let mut copy_after_drag = |reverse, interactions: Vec<Vec<egui::Event>>| {
            frame(vec![escape()]);
            let (a, b) = if reverse {
                (at(second, 6), at(first, 2))
            } else {
                (at(first, 2), at(second, 6))
            };
            frame(vec![egui::Event::PointerMoved(a), button(a, true)]);
            frame(vec![egui::Event::PointerMoved(b)]);
            frame(vec![button(b, false)]);
            for events in interactions {
                frame(events);
            }
            frame(vec![egui::Event::Copy])
                .platform_output
                .commands
                .into_iter()
                .find_map(|cmd| match cmd {
                    egui::OutputCommand::CopyText(text) => Some(text),
                    _ => None,
                })
        };
        let both = "rst@example.test\n\nsecond@example.test";
        let reverse_edge = "first@example.test\n\nsecond";
        for reverse in [false, true] {
            use egui::{Key::*, Modifiers};
            for (key, modifiers, forward, backward) in [
                (
                    ArrowRight,
                    Modifiers::SHIFT,
                    "rst@example.test\n\nsecond@",
                    "st@example.test\n\nsecond",
                ),
                (
                    ArrowLeft,
                    Modifiers::SHIFT,
                    "rst@example.test\n\nsecon",
                    "irst@example.test\n\nsecond",
                ),
                (ArrowLeft, Modifiers::NONE, both, first),
                (
                    ArrowRight,
                    select_word,
                    "rst@example.test\n\nsecond@example",
                    "@example.test\n\nsecond",
                ),
                (ArrowLeft, select_word, both, reverse_edge),
                (ArrowRight, Modifiers::NONE, second, reverse_edge),
                (A, Modifiers::COMMAND, both, first),
                (End, Modifiers::SHIFT, both, reverse_edge),
                (Home, Modifiers::SHIFT, both, reverse_edge),
            ] {
                let event = egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                };
                assert_eq!(
                    copy_after_drag(reverse, vec![vec![event]]).as_deref(),
                    Some(if reverse { backward } else { forward }),
                    "{key:?}"
                );
            }
            for (destination, forward, backward) in [
                (at(first, 4), "rs", "t@example.test\n\nsecond"),
                (at(second, 4), "rst@example.test\n\nseco", "nd"),
            ] {
                let shifted = |pressed| egui::Event::PointerButton {
                    pos: destination,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::SHIFT,
                };
                let events = vec![
                    vec![egui::Event::PointerMoved(destination), shifted(true)],
                    vec![shifted(false)],
                ];
                assert_eq!(
                    copy_after_drag(reverse, events).as_deref(),
                    Some(if reverse { backward } else { forward })
                );
            }
        }
    }

    #[test]
    fn copy_email_copies_the_selected_row_and_briefly_shows_confirmation() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::ui::theme::apply(&ctx);
        let mut app = account_test_app(AppConfig {
            accounts: vec![
                Account::new("first@example.test"),
                Account {
                    enabled: false,
                    ..Account::new("  second@example.test  ")
                },
                Account::new(" "),
            ],
            ..Default::default()
        });
        let mut render = |time, events| {
            let input = egui::RawInput {
                time: Some(time),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                super::show(ui, &mut app);
            })
        };
        let button_centers = |frame: &egui::FullOutput, label: &str| {
            let tree = frame.platform_output.accesskit_update.as_ref().unwrap();
            let mut centers: Vec<_> = tree
                .nodes
                .iter()
                .filter(|(_, node)| node.label() == Some(label))
                .filter_map(|(_, node)| node.bounds())
                .map(|bounds| {
                    egui::pos2(
                        ((bounds.x0 + bounds.x1) / 2.0) as f32,
                        ((bounds.y0 + bounds.y1) / 2.0) as f32,
                    )
                })
                .collect();
            centers.sort_by(|a, b| a.y.total_cmp(&b.y));
            centers
        };
        let clipboard = |frame: egui::FullOutput| {
            frame
                .platform_output
                .commands
                .into_iter()
                .find_map(|command| match command {
                    egui::OutputCommand::CopyText(text) => Some(text),
                    _ => None,
                })
        };
        let idle = button_centers(&render(0.0, vec![]), "Copy email");
        assert_eq!(idle.len(), 3);
        assert_eq!(clipboard(render(0.2, click(idle[2]))), None);
        let selected = idle[1];
        for time in [1.0, 2.5] {
            assert_eq!(
                clipboard(render(time, click(selected))).as_deref(),
                Some("second@example.test")
            );
            assert_eq!(
                button_centers(&render(time + 0.1, vec![]), "Email copied"),
                [selected]
            );
        }
        assert_eq!(
            button_centers(&render(4.4, vec![]), "Email copied"),
            [selected]
        );
        assert_eq!(button_centers(&render(4.6, vec![]), "Copy email"), idle);

        // The click target extends past the painted tile. The eight-point gap
        // between Copy and Edit is split at its midpoint in favor of Edit.
        let center = idle[0];
        let half_tile = super::ACCOUNT_TILE_SIZE / 2.0;
        for (time, dx, dy, copied) in [
            (6.0, 0.0, -(half_tile + 5.0), true),
            (7.0, 0.0, -(half_tile + 6.0), false),
            (8.0, half_tile + 3.0, 0.0, true),
            (9.0, half_tile + 4.0, -(half_tile + 4.0), false),
            (10.0, half_tile + 4.0, 0.0, false),
        ] {
            let commands = render(time, click(center + egui::vec2(dx, dy)));
            assert_eq!(
                clipboard(commands).as_deref(),
                copied.then_some("first@example.test")
            );
        }
        assert_eq!(
            app.editing_account
                .as_ref()
                .map(|account| account.username.as_str()),
            Some("first@example.test")
        );
    }

    #[test]
    fn a_delayed_copy_action_uses_the_current_row_for_its_account_id() {
        use egui::accesskit::{Action, ActionRequest, TreeId};
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let record = Account::new("before@example.test");
        let mut app = account_test_app(AppConfig {
            accounts: vec![record],
            ..Default::default()
        });
        let render = |app: &mut AutoLoginApp, events| {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    super::show(ui, app);
                },
            )
        };
        let tree = render(&mut app, vec![])
            .platform_output
            .accesskit_update
            .unwrap();
        let copy_id = tree
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Copy email"))
            .unwrap()
            .0;
        let press = || {
            egui::Event::AccessKitActionRequest(ActionRequest {
                action: Action::Click,
                target_tree: TreeId::ROOT,
                target_node: copy_id,
                data: None,
            })
        };
        let copied = |frame: egui::FullOutput| {
            frame
                .platform_output
                .commands
                .into_iter()
                .find_map(|cmd| match cmd {
                    egui::OutputCommand::CopyText(email) => Some(email),
                    _ => None,
                })
        };
        app.config.accounts[0].username = "current@example.test".into();
        render(&mut app, vec![]);
        assert_eq!(
            copied(render(&mut app, vec![press()])).as_deref(),
            Some("current@example.test")
        );
        app.config.accounts[0] = Account::new("replacement@example.test");
        render(&mut app, vec![]);
        assert_eq!(copied(render(&mut app, vec![press()])), None);
    }

    #[test]
    fn action_hover_starts_at_the_edge_of_the_painted_button() {
        let ctx = egui::Context::default();
        crate::ui::theme::apply(&ctx);
        ctx.global_style_mut(|style| style.animation_time = 0.0);
        let mut rect = egui::Rect::NOTHING;
        let mut render = |pos: Option<egui::Pos2>| {
            let input = egui::RawInput {
                events: pos.into_iter().map(egui::Event::PointerMoved).collect(),
                ..Default::default()
            };
            let frame = ctx.run_ui(input, |ui| {
                ui.add_space(12.0);
                rect = super::account_action_button(ui, super::AccountActionIcon::Edit, true).rect;
            });
            (rect, frame)
        };
        let (button, _) = render(None);
        assert_eq!(button.size(), egui::Vec2::splat(super::ACCOUNT_TILE_SIZE));
        for (offset, expected_hover) in [(-0.25, true), (0.25, false)] {
            let (_, frame) = render(Some(button.right_center() + egui::vec2(offset, 0.0)));
            let painted = frame.shapes.iter().any(|item| {
                matches!(&item.shape,
                egui::Shape::Rect(shape) if shape.fill == crate::ui::theme::ACCENT_SOFT
                    && shape.rect == button)
            });
            assert_eq!(painted, expected_hover);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn enter_click_routes_by_row_and_setup_opens_the_selected_account() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::ui::theme::apply(&ctx);
        let mut config = AppConfig::default();
        let mut configured = Account::new("first@example.test");
        configured.vm_target = "Work desktop".into();
        configured.vm_profile = "First profile".into();
        configured.enabled = false;
        config.accounts.push(configured);
        let legacy = Account {
            vm_target: "Unscoped desktop".into(),
            ..Account::new("second@example.test")
        };
        config.accounts.push(legacy);
        let mut app = account_test_app(config);
        let mut actions = super::AccountRowActions::default();
        let render = |events, allow_enter, actions: &mut super::AccountRowActions| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(crate::app::MIN_MAIN_WINDOW_WIDTH, 450.0),
                )),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                for account in &app.config.accounts {
                    ui.push_id(&account.id, |ui| {
                        super::show_account_row(
                            ui,
                            account,
                            account.enabled,
                            super::AccountRowControls {
                                toggle: false,
                                enter: allow_enter,
                                edit: true,
                                delete: true,
                                edit_disabled_reason: None,
                            },
                            actions,
                        );
                    });
                }
            })
        };
        let output = render(vec![], true, &mut actions);
        let nodes = &output.platform_output.accesskit_update.unwrap().nodes;
        let button_bounds = |label| {
            let mut rects: Vec<_> = nodes
                .iter()
                .map(|(_, node)| node)
                .filter(|node| {
                    node.role() == egui::accesskit::Role::Button && node.label() == Some(label)
                })
                .map(|node| {
                    let rect = node.bounds().unwrap();
                    egui::Rect::from_min_max(
                        egui::pos2(rect.x0 as f32, rect.y0 as f32),
                        egui::pos2(rect.x1 as f32, rect.y1 as f32),
                    )
                })
                .collect();
            rects.sort_by(|a, b| a.top().total_cmp(&b.top()));
            assert_eq!(rects.len(), 2);
            rects
        };
        let [open, copy, edit, delete] = [
            "Open desktop",
            "Copy email",
            "Edit account",
            "Delete account",
        ]
        .map(button_bounds);
        for row in 0..open.len() {
            let buttons = [open[row], copy[row], edit[row], delete[row]];
            for button in buttons {
                assert_eq!(button.size(), egui::Vec2::splat(super::ACCOUNT_TILE_SIZE));
                assert_eq!(button.top(), open[row].top());
            }
            for pair in buttons.windows(2) {
                assert_eq!(pair[1].left() - pair[0].right(), super::TABLE_SPACING);
            }
            assert!(delete[row].right() <= crate::app::MIN_MAIN_WINDOW_WIDTH);
        }
        render(click(open[0].center()), true, &mut actions);
        assert_eq!(
            actions.enter_account.take().unwrap(),
            app.config.accounts[0].id
        );
        render(vec![], false, &mut actions);
        render(click(open[0].center()), false, &mut actions);
        assert!(actions.enter_account.is_none());
        render(vec![], true, &mut actions);
        render(click(open[1].center()), true, &mut actions);
        let id = actions.enter_account.take().unwrap();
        assert_eq!(id, app.config.accounts[1].id);
        super::enter_account(&ctx, &mut app, &id);
        assert_eq!(app.editing_account.as_ref().unwrap().id, id);
        assert!(!super::poll_device_launch(&ctx, &mut app));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn only_a_saved_valid_desktop_id_enables_open_desktop_on_windows() {
        for (target, can_open) in [
            ("7527e219-c1c6-4983-8f45-da55db2fc376", true),
            ("", false),
            ("Legacy desktop name", false),
            ("00000000-0000-0000-0000-000000000000", false),
        ] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            crate::ui::theme::apply(&ctx);
            let mut account = Account::new("user@example.test");
            account.vm_target = target.into();
            let mut actions = super::AccountRowActions::default();
            let render = |events, actions: &mut super::AccountRowActions| {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(crate::app::MIN_MAIN_WINDOW_WIDTH, 450.0),
                    )),
                    events,
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| {
                    super::show_account_row(
                        ui,
                        &account,
                        true,
                        super::AccountRowControls {
                            toggle: true,
                            enter: true,
                            edit: true,
                            delete: true,
                            edit_disabled_reason: None,
                        },
                        actions,
                    );
                })
            };
            let frame = render(vec![], &mut actions);
            let tree = frame.platform_output.accesskit_update.unwrap();
            let open = tree.nodes.iter().map(|(_, node)| node).find(|node| {
                node.role() == egui::accesskit::Role::Button && node.label() == Some("Open desktop")
            });
            assert_eq!(
                open.is_some_and(|node| !node.is_disabled()),
                can_open,
                "{target}"
            );
            if let Some(bounds) = open.and_then(|node| node.bounds()) {
                let center = egui::pos2(
                    ((bounds.x0 + bounds.x1) / 2.0) as f32,
                    ((bounds.y0 + bounds.y1) / 2.0) as f32,
                );
                render(click(center), &mut actions);
            }
            assert_eq!(
                actions.enter_account.as_ref(),
                can_open.then_some(&account.id)
            );
            assert!(actions.edit_account.is_none());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn device_picker_shows_the_full_error_after_a_pending_lookup() {
        let ctx = egui::Context::default();
        crate::ui::theme::apply(&ctx);
        let mut draft = Account::new("user@example.test");
        let pending =
            super::DeviceTask::<super::DeviceChoices>(Arc::new(std::sync::OnceLock::new()));
        let id = egui::Id::new(("windows_app_devices", &draft.id));
        ctx.data_mut(|data| data.insert_temp(id, pending.clone()));
        let mut render = |events| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(480.0, 428.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.add_space(150.0);
                    super::show_device_picker(ui, &mut draft, 320.0, || {
                        panic!("Listing devices must not request Screen Recording")
                    });
                },
            )
        };
        let editor = render(vec![]);
        render(click(
            visible_text_rects(&editor, "Choose device…")[0].center(),
        ));
        let loading = render(vec![]);
        assert_eq!(
            visible_text_rects(&loading, "Reading Windows App devices…").len(),
            1
        );

        let error = "Could not read the device list from Windows App. Open the Devices tab in the intended work profile and wait for its desktops to appear, then refresh the list.";
        assert!(pending.0.set(Err(error.into())).is_ok());
        render(vec![]);
        let menu = render(vec![]);
        let message = menu
            .shapes
            .iter()
            .find_map(|item| match &item.shape {
                egui::Shape::Text(text) if text.galley.text() == error => {
                    Some((text, item.clip_rect))
                }
                _ => None,
            })
            .expect("lookup error must be shown");
        let (text, clip) = message;
        assert!(text.galley.rows.len() >= 3 && !text.galley.elided);
        assert_eq!(text.galley.job.halign, egui::Align::Min);
        assert!(
            !text.galley.job.justify,
            "wrapped lookup errors stretch words"
        );
        assert!(
            clip.contains_rect(text.visual_bounding_rect()),
            "lookup error is clipped"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn locked_vm_switch_requests_permission_only_on_explicit_opt_in() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        crate::ui::theme::apply(&ctx);
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        let allowed = std::cell::Cell::new(false);
        let requests = std::cell::Cell::new(0);
        let checks = std::cell::Cell::new(0);
        let supported = std::cell::Cell::new(true);
        let label = "Reconnect when locked";
        let settings_hint = "Allow Screen Recording for Windows App AutoLogin.";
        let opens = std::cell::Cell::new(0);
        let mut account = Account::new("user@example.test");
        let render = |account: &mut Account, events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(440.0, 200.0),
                )),
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                super::show_locked_vm_reconnect(
                    ui,
                    account,
                    supported.get(),
                    || {
                        checks.set(checks.get() + 1);
                        allowed.get()
                    },
                    || {
                        requests.set(requests.get() + 1);
                        false
                    },
                    || {
                        opens.set(opens.get() + 1);
                        true
                    },
                )
            })
        };
        assert!(visible_text_rects(&render(&mut account, vec![]), label).is_empty());
        assert_eq!(checks.get(), 0);
        account.vm_target = "Cloud PC".into();
        account.vm_device_id = "open-window".into();
        let frame = render(&mut account, vec![]);
        let switch_label = visible_text_rects(&frame, label)[0].center();
        let tree = frame.platform_output.accesskit_update.as_ref().unwrap();
        let (switch_id, node) = tree
            .nodes
            .iter()
            .find(|(_, node)| {
                node.role() == egui::accesskit::Role::CheckBox && node.label() == Some(label)
            })
            .unwrap();
        assert_eq!(node.toggled(), Some(egui::accesskit::Toggled::True));
        let bounds = node.bounds().unwrap();
        let switch = egui::pos2(
            ((bounds.x0 + bounds.x1) / 2.0) as f32,
            ((bounds.y0 + bounds.y1) / 2.0) as f32,
        );
        assert!(!visible_text_rects(&frame, settings_hint).is_empty());
        assert_eq!(checks.get(), 1);
        let label_click = render(&mut account, click(switch_label));
        assert!(account.reconnect_locked_vm);
        assert_ne!(
            label_click.platform_output.accesskit_update.unwrap().focus,
            *switch_id
        );
        assert_eq!(checks.get(), 1);
        assert_eq!(requests.get(), 0);
        render(&mut account, click(switch));
        assert!(!account.reconnect_locked_vm);
        render(&mut account, click(switch_label));
        assert!(!account.reconnect_locked_vm);
        assert_eq!(requests.get(), 0);
        supported.set(false);
        let unsupported = render(&mut account, click(switch));
        assert!(!account.reconnect_locked_vm);
        assert!(!visible_text_rects(
            &unsupported,
            "Automatic reconnect requires macOS 14 or later."
        )
        .is_empty());
        let info = tree
            .nodes
            .iter()
            .find_map(|(_, node)| {
                (node.role() == egui::accesskit::Role::Button
                    && node.label() == Some("About Reconnect when locked"))
                .then(|| node.bounds().unwrap())
            })
            .expect("reconnect info button");
        let info_center = egui::pos2(
            ((info.x0 + info.x1) / 2.0) as f32,
            ((info.y0 + info.y1) / 2.0) as f32,
        );
        assert!(visible_text_rects(&unsupported, super::RECONNECT_HELP).is_empty());
        render(&mut account, click(info_center));
        let opened = render(&mut account, vec![]);
        assert_eq!(visible_text_rects(&opened, super::RECONNECT_HELP).len(), 1);
        assert_eq!(visible_text_rects(&opened, "When it runs").len(), 1);
        assert!(!account.reconnect_locked_vm);
        assert_eq!(opens.get(), 0);
        render(&mut account, click(info_center));
        let closed = render(&mut account, vec![]);
        assert!(visible_text_rects(&closed, super::RECONNECT_HELP).is_empty());
        assert_eq!(checks.get(), 1);
        assert_eq!(requests.get(), 0);
        supported.set(true);
        render(&mut account, vec![]);
        let denied = render(&mut account, click(switch));
        assert!(account.reconnect_locked_vm);
        assert!(!visible_text_rects(&denied, settings_hint).is_empty());
        assert_eq!(requests.get(), 1);
        render(&mut account, vec![]);
        assert_eq!(requests.get(), 1);
        assert_eq!(opens.get(), 0);
        let settings_button = visible_text_rects(&denied, "Open System Settings…")[0].center();
        render(&mut account, click(settings_button));
        assert_eq!(opens.get(), 1);
        assert_eq!(requests.get(), 1);
        render(&mut account, click(switch));
        assert!(!account.reconnect_locked_vm);
        render(&mut account, click(switch));
        assert!(account.reconnect_locked_vm);
        assert_eq!(requests.get(), 2);
        render(&mut account, click(switch));
        assert!(!account.reconnect_locked_vm);
        allowed.set(true);
        let granted = render(&mut account, click(switch));
        assert!(account.reconnect_locked_vm);
        let label_color = granted.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(text.galley.job.sections[0].format.color)
            }
            _ => None,
        });
        assert_eq!(label_color, Some(crate::ui::theme::TEXT));
        assert!(visible_text_rects(&granted, settings_hint).is_empty());
        assert!(visible_text_rects(&granted, "Open System Settings…").is_empty());
        assert!(visible_text_rects(
            &granted,
            "Reconnect this desktop when Windows shows the password screen."
        )
        .is_empty());
        assert_eq!(requests.get(), 2);
        let host_hint =
            "Reconnect uses the Remote PC address to identify this desktop across accounts.";
        assert!(visible_text_rects(&granted, host_hint).is_empty());
        assert!(visible_text_rects(&render(&mut account, vec![]), host_hint).is_empty());
        account.remote_pc = "myvm.example.test".into();
        assert!(visible_text_rects(&render(&mut account, vec![]), host_hint).is_empty());
        let key_press = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let tab = render(&mut account, vec![key_press(egui::Key::Tab)]);
        if tab.platform_output.accesskit_update.unwrap().focus != *switch_id {
            let next = render(&mut account, vec![key_press(egui::Key::Tab)]);
            assert_eq!(
                next.platform_output.accesskit_update.unwrap().focus,
                *switch_id
            );
        }
        render(&mut account, vec![key_press(egui::Key::Space)]);
        assert!(!account.reconnect_locked_vm);
        render(&mut account, vec![key_press(egui::Key::Enter)]);
        assert!(account.reconnect_locked_vm);
        assert_eq!(requests.get(), 2);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn device_picker_selects_and_clears_a_profile_scoped_device_in_the_draft() {
        for (reconnect, selected_name, selected_id, expected_host) in [
            (
                true,
                "Selected desktop",
                "bookmark:fixture",
                "rdp.example.test",
            ),
            (true, "Closed desktop", "workspace:closed", ""),
            (
                false,
                "Selected desktop",
                "bookmark:fixture",
                "rdp.example.test",
            ),
        ] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            crate::ui::theme::apply(&ctx);
            ctx.all_styles_mut(|style| style.animation_time = 0.0);
            let app = account_test_app(config_with_account(true));
            let account = app.config.accounts[0].clone();
            let mut draft = account.clone();
            assert!(draft.reconnect_locked_vm);
            if !reconnect {
                draft.reconnect_locked_vm = false;
            }
            draft.remote_pc = "previous.example".into();
            let notice = "The list from Windows App may be incomplete. Refresh devices to look for more desktops.";
            let task = super::DeviceTask(Arc::new(std::sync::OnceLock::from(Ok(
                super::DeviceChoices {
                    open: vec![super::DeviceChoice {
                        id: "bookmark:fixture".into(),
                        name: "Selected desktop".into(),
                        owner: "Work profile".into(),
                        remote_pc: Some("rdp.example.test".into()),
                        ambiguous: false,
                    }],
                    saved: vec![super::DeviceChoice {
                        id: "workspace:closed".into(),
                        name: "Closed desktop".into(),
                        owner: "Work profile".into(),
                        remote_pc: None,
                        ambiguous: false,
                    }],
                    notices: vec![notice],
                },
            ))));
            ctx.data_mut(|data| {
                data.insert_temp(egui::Id::new(("windows_app_devices", &account.id)), task)
            });
            let picker_bounds = Cell::new(egui::Rect::NOTHING);
            let permission_calls = Cell::new(0);
            let render = |events, draft: &mut Account| {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(508.0, crate::app::FULL_WINDOW_HEIGHT),
                    )),
                    events,
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| {
                    let picker = super::show_device_picker(ui, draft, 332.0, || {
                        permission_calls.set(permission_calls.get() + 1);
                        false
                    });
                    picker_bounds.set(picker.rect);
                })
            };
            render(vec![], &mut draft);
            let editor = render(vec![], &mut draft);
            let choose = visible_text_rects(&editor, "Choose device…")[0].center();
            render(click(choose), &mut draft);
            render(vec![], &mut draft);
            let menu = render(vec![], &mut draft);
            assert_eq!(visible_text_rects(&menu, "Open windows").len(), 1);
            assert_eq!(visible_text_rects(&menu, "Saved desktops").len(), 1);
            assert_eq!(visible_text_rects(&menu, "Closed desktop").len(), 1);
            let message = menu
                .shapes
                .iter()
                .find_map(|item| match &item.shape {
                    egui::Shape::Text(text) if text.galley.text() == notice => Some(text),
                    _ => None,
                })
                .expect("the device list notice must be shown");
            assert!(message.galley.rows.len() > 1 && !message.galley.elided);
            assert_eq!(message.galley.job.halign, egui::Align::Min);
            assert!(!message.galley.job.justify, "wrapped notices stretch words");
            let row = visible_text_rects(&menu, selected_name)[0];
            let right_edge = picker_bounds.get().right() - 16.0;
            assert!(right_edge > row.right());
            let hit = egui::pos2(right_edge, row.center().y);
            render(vec![egui::Event::PointerMoved(hit)], &mut draft);
            let hover = render(vec![], &mut draft);
            assert!(hover.shapes.iter().any(|item| matches!(
                &item.shape, egui::Shape::Rect(shape)
                    if shape.fill == crate::ui::theme::SURFACE && shape.rect.contains(hit)
            )));
            assert_eq!(visible_text_rects(&hover, selected_name)[0], row);
            assert_eq!(
                visible_text_rects(&hover, "Closed desktop"),
                visible_text_rects(&menu, "Closed desktop")
            );
            assert_eq!(permission_calls.get(), 0);
            render(click(hit), &mut draft);
            assert_eq!(permission_calls.get(), usize::from(reconnect));
            assert_eq!(draft.vm_device_id, selected_id);
            assert_eq!(draft.vm_profile, "Work profile");
            assert_eq!(draft.remote_pc, expected_host);
            assert_eq!(draft.reconnect_locked_vm, reconnect);
            draft.remote_pc = "selected.example".into();
            let editor = render(vec![], &mut draft);
            let bound_device =
                visible_text_rects(&editor, &format!("{selected_name} · Work profile"))[0].center();
            render(click(bound_device), &mut draft);
            // The popup remeasures after a selected target adds its Clear action.
            render(vec![], &mut draft);
            let menu = render(vec![], &mut draft);
            assert_eq!(visible_text_rects(&menu, "Refresh devices").len(), 1);
            let row = visible_text_rects(&menu, selected_name)[0];
            render(click(row.center()), &mut draft);
            let retained_host = if expected_host.is_empty() {
                "selected.example"
            } else {
                expected_host
            };
            assert_eq!(draft.remote_pc, retained_host);
            render(vec![], &mut draft);
            render(click(bound_device), &mut draft);
            render(vec![], &mut draft);
            let menu = render(vec![], &mut draft);
            let clear = visible_text_rects(&menu, "Clear selection")[0].center();
            // The popup itself accepts clicks in its padding, so the ordinary
            // five-point tolerance does not extend a menu action's target.
            let tree = menu.platform_output.accesskit_update.unwrap();
            let (_, button) = tree
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some("Clear selection"))
                .unwrap();
            let bounds = button.bounds().unwrap();
            render(
                click(egui::pos2(clear.x, bounds.y0 as f32 - 1.0)),
                &mut draft,
            );
            assert_eq!(draft.vm_device_id, selected_id);
            render(click(clear), &mut draft);
            assert_eq!(permission_calls.get(), 2 * usize::from(reconnect));
            assert!(draft.vm_target.is_empty());
            assert!(draft.vm_profile.is_empty());
            assert!(draft.vm_device_id.is_empty());
            assert!(draft.remote_pc.is_empty());
            assert_eq!(draft.reconnect_locked_vm, reconnect);
            assert!(app.config.accounts[0].vm_profile.is_empty());
            assert!(app.config.accounts[0].vm_target.is_empty());
        }
    }

    #[test]
    fn pending_device_launch_reports_failures_and_debounces_accepted_requests() {
        let ctx = egui::Context::default();
        let mut app = account_test_app(AppConfig::default());
        let id = egui::Id::new("open_windows_app_device");
        let task = super::DeviceTask(Arc::new(std::sync::OnceLock::new()));
        let mut pending = super::PendingDeviceLaunch {
            task: task.clone(),
            started: Instant::now(),
        };
        ctx.data_mut(|data| data.insert_temp(id, pending.clone()));
        assert!(super::poll_device_launch(&ctx, &mut app));
        task.0
            .set(Err("The device is unavailable.".into()))
            .unwrap();
        app.set_status("Settings is visible");
        let _ = ctx.run_ui(Default::default(), |ui| {
            crate::ui::settings::show(ui, &mut app);
        });
        assert_eq!(
            app.status_message.as_ref().unwrap().0,
            "Settings is visible"
        );
        let _ = ctx.run_ui(Default::default(), |ui| {
            super::show(ui, &mut app);
        });
        assert_eq!(
            app.status_message.as_ref().unwrap().0,
            "The device is unavailable."
        );
        pending.task = super::DeviceTask(Arc::new(std::sync::OnceLock::from(Ok(()))));
        ctx.data_mut(|data| data.insert_temp(id, pending.clone()));
        assert!(super::poll_device_launch(&ctx, &mut app));
        pending.started -= Duration::from_secs(2);
        ctx.data_mut(|data| data.insert_temp(id, pending));
        assert!(!super::poll_device_launch(&ctx, &mut app));
    }

    #[test]
    fn add_account_opens_a_new_draft_from_the_empty_card_and_table_header() {
        for populated in [false, true] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            crate::ui::theme::apply(&ctx);
            let mut config = AppConfig::default();
            if populated {
                config.accounts.push(Account::new("existing@example.test"));
            }
            let mut app = account_test_app(config);
            let mut render = |events| {
                ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(420.0, 320.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        super::show(ui, &mut app);
                    },
                )
            };
            let frame = render(vec![]);
            let tree = frame.platform_output.accesskit_update.as_ref().unwrap();
            let mut buttons = tree.nodes.iter().map(|(_, node)| node).filter(|node| {
                node.role() == egui::accesskit::Role::Button && node.label() == Some("Add Account")
            });
            let bounds = buttons.next().unwrap().bounds().unwrap();
            assert!(buttons.next().is_none());
            let center = egui::pos2(
                ((bounds.x0 + bounds.x1) / 2.0) as f32,
                ((bounds.y0 + bounds.y1) / 2.0) as f32,
            );
            assert!(visible_text_rects(&frame, "Accounts").is_empty());
            let press = if populated {
                let header = visible_text_rects(&frame, "ACTIONS")[0];
                assert!(header.y_range().contains(center.y) && header.right() < bounds.x0 as f32);
                assert_eq!((bounds.width(), bounds.height()), (31.0, 24.0));
                egui::pos2(bounds.x0 as f32 + 1.0, center.y)
            } else {
                assert!(visible_text_rects(&frame, "No accounts yet")[0].bottom() < center.y);
                center
            };
            render(click(press));
            assert!(app.editing_account.as_ref().unwrap().username.is_empty());
        }
    }

    #[test]
    fn account_table_grows_to_five_rows_even_from_a_short_viewport() {
        let ctx = egui::Context::default();
        crate::ui::theme::apply(&ctx);
        let mut app = account_test_app(AppConfig::default());
        let mut heights = Vec::new();
        for count in 0..=6 {
            if count > 0 {
                app.config
                    .accounts
                    .push(Account::new(format!("row{count}@example.test")));
            }
            let mut height_at = |viewport_height| {
                let mut measured = 0.0;
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(560.0, viewport_height),
                    )),
                    ..Default::default()
                };
                let _ = ctx.run_ui(input, |ui| measured = super::show(ui, &mut app));
                measured
            };
            let full = height_at(600.0);
            assert!((full - height_at(150.0)).abs() < 1.0, "count={count}");
            heights.push(full);
        }
        assert!(heights[0] > 0.0 && heights[0] < heights[5]);
        for row_count in 2..=5 {
            assert_eq!(heights[row_count] - heights[row_count - 1], 50.0);
        }
        assert_eq!(heights[5], heights[6]);
    }

    #[test]
    fn main_window_fits_a_long_work_email_on_one_line() {
        for scale in [1.0, 2.0] {
            for widest in [
                "ALEXANDER.GREEN@EXAMPLE.TEST",
                "alexandra.robertson@engineering.example",
            ] {
                let ctx = egui::Context::default();
                ctx.enable_accesskit();
                crate::ui::theme::apply(&ctx);
                let emails = ["lilli.lillie.lilli@example.test", widest];
                let mut app = account_test_app(AppConfig {
                    accounts: emails
                        .map(|email| Account {
                            vm_target: uuid::Uuid::new_v4().to_string(),
                            ..Account::new(email)
                        })
                        .into(),
                    ..Default::default()
                });
                let input = |width| {
                    let mut input = egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 320.0),
                        )),
                        ..Default::default()
                    };
                    input
                        .viewports
                        .get_mut(&egui::ViewportId::ROOT)
                        .unwrap()
                        .native_pixels_per_point = Some(scale);
                    input
                };
                let _ = ctx.run_ui(input(crate::app::MIN_MAIN_WINDOW_WIDTH), |_| {});
                let width = super::main_window_width(&ctx, &app.config.accounts);
                let frame = ctx.run_ui(input(width), |ui| {
                    crate::ui::theme::tab_content_frame().show(ui, |ui| super::show(ui, &mut app));
                });
                let nodes = &frame
                    .platform_output
                    .accesskit_update
                    .as_ref()
                    .unwrap()
                    .nodes;
                let bounds_for = |label: &str| {
                    nodes
                        .iter()
                        .map(|(_, node)| node)
                        .find(|node| node.label() == Some(label))
                        .unwrap()
                        .bounds()
                        .unwrap()
                };
                let switch = bounds_for(&format!("Enable account {widest}"));
                let email_right = ((switch.x0 + switch.x1) * 0.5) as f32
                    - super::STATE_COLUMN_WIDTH * 0.5
                    - super::TABLE_SPACING;
                for email in emails {
                    let label = frame
                        .shapes
                        .iter()
                        .find_map(|item| match &item.shape {
                            egui::Shape::Text(text)
                                if text.galley.text() == email
                                    && item
                                        .clip_rect
                                        .contains_rect(text.visual_bounding_rect()) =>
                            {
                                Some(text)
                            }
                            _ => None,
                        })
                        .expect("visible account email");
                    assert_eq!(label.galley.rows.len(), 1);
                    assert!(!label.galley.elided);
                    if email == widest {
                        let slack = email_right - label.visual_bounding_rect().right();
                        assert!(
                            (-1.0..=4.0).contains(&slack),
                            "{email} at {scale}x: {slack}"
                        );
                    }
                }
                for label in [
                    "Open desktop",
                    "Copy email",
                    "Edit account",
                    "Delete account",
                ] {
                    let button = bounds_for(label);
                    assert!(
                        button.x0 >= switch.x1 && button.x1 <= f64::from(width),
                        "{label}"
                    );
                    assert_eq!(button.width(), f64::from(super::ACCOUNT_TILE_SIZE));
                }
            }
        }
    }

    #[test]
    fn table_headers_and_controls_align_at_both_ends_of_the_list() {
        for (width, count, scale) in [
            (586.0, 2, 1.0),
            (586.0, 2, 2.0),
            (420.0, 8, 1.0),
            (420.0, 8, 2.0),
        ] {
            let ctx = egui::Context::default();
            crate::ui::theme::apply(&ctx);
            ctx.global_style_mut(|style| style.animation_time = 0.0);
            let mut config = AppConfig::default();
            config.accounts = (0..count)
                .map(|idx| Account::new(format!("r{idx}@a.test")))
                .collect();
            let mut app = account_test_app(config);
            let mut render = |events| {
                let mut input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 400.0),
                    )),
                    events,
                    ..Default::default()
                };
                input
                    .viewports
                    .get_mut(&egui::ViewportId::ROOT)
                    .unwrap()
                    .native_pixels_per_point = Some(scale);
                ctx.run_ui(input, |ui| {
                    super::show(ui, &mut app);
                })
            };
            let frame = render(vec![]);
            let text = |frame: &egui::FullOutput, label: &str| visible_text_rects(frame, label)[0];
            let close = |a: f32, b: f32| assert!((a - b).abs() <= 1.0, "{a} vs {b}");
            let card = frame
                .shapes
                .iter()
                .find_map(|item| match &item.shape {
                    egui::Shape::Rect(r)
                        if r.fill == egui::Color32::WHITE
                            && r.stroke.color == crate::ui::theme::STROKE =>
                    {
                        Some(r.rect)
                    }
                    _ => None,
                })
                .unwrap();
            let header = text(&frame, "EMAIL ADDRESS");
            let first = text(&frame, "r0@a.test");
            close(header.left(), first.left());
            let add = frame
                .shapes
                .iter()
                .find_map(|item| match &item.shape {
                    egui::Shape::Circle(circle) if circle.fill == crate::ui::theme::ACCENT => {
                        Some(circle.visual_bounding_rect())
                    }
                    _ => None,
                })
                .expect("add button background");
            let first_tile = frame
                .shapes
                .iter()
                .find_map(|item| match &item.shape {
                    egui::Shape::Rect(r)
                        if r.rect.size() == egui::Vec2::splat(super::ACCOUNT_TILE_SIZE)
                            && r.rect.right() < first.left()
                            && r.rect.y_range().contains(first.center().y) =>
                    {
                        Some(r.rect)
                    }
                    _ => None,
                })
                .expect("first row's monogram");
            close(header.center().y, add.center().y);
            let inset = first_tile.left() - (card.left() + 1.0);
            assert_eq!(add.top() - (card.top() + 1.0), inset);
            assert_eq!(first_tile.top() - add.bottom(), inset);
            let mut last = frame;
            if count > super::MAX_VISIBLE_ACCOUNT_ROWS {
                assert!(!visible_text_rects(&last, "r4@a.test").is_empty());
                assert!(visible_text_rects(&last, "r5@a.test").is_empty());
                render(vec![
                    egui::Event::PointerMoved(first.center()),
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Page,
                        delta: egui::vec2(0.0, -4.0),
                        phase: egui::TouchPhase::Move,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]);
                for _ in 0..32 {
                    last = render(vec![]);
                }
            }
            assert_eq!(text(&last, "EMAIL ADDRESS"), header);
            let last_text = text(&last, &format!("r{}@a.test", count - 1));
            close(last_text.left(), header.left());
            let track = last
                .shapes
                .iter()
                .find_map(|item| match &item.shape {
                    egui::Shape::Rect(r)
                        if r.rect.size() == egui::vec2(32.0, 18.0)
                            && (r.rect.center().y - last_text.center().y).abs() <= 2.0 =>
                    {
                        Some(r.rect)
                    }
                    _ => None,
                })
                .unwrap();
            close(text(&last, "ENABLED").center().x, track.center().x);
            close(
                track.center().y,
                card.bottom() - 1.0 - super::ACCOUNT_ROW_HEIGHT * 0.5,
            );
            let monogram = last
                .shapes
                .iter()
                .find_map(|item| match &item.shape {
                    egui::Shape::Rect(r)
                        if r.rect.size() == egui::Vec2::splat(super::ACCOUNT_TILE_SIZE)
                            && r.rect.right() < last_text.left()
                            && r.rect.y_range().contains(track.center().y) =>
                    {
                        Some(r.rect)
                    }
                    _ => None,
                })
                .expect("last row's monogram");
            assert_eq!(
                monogram.left() - card.left(),
                card.bottom() - monogram.bottom()
            );

            let pointer = egui::pos2(card.right() - super::ACCOUNT_TILE_SIZE, track.center().y);
            let hovered = render(vec![egui::Event::PointerMoved(pointer)]);
            let delete = hovered
                .shapes
                .iter()
                .find_map(|item| match &item.shape {
                    egui::Shape::Rect(r)
                        if r.fill == crate::ui::theme::DANGER_SOFT && r.rect.contains(pointer) =>
                    {
                        Some(r.rect)
                    }
                    _ => None,
                })
                .expect("last row's delete button hover background");
            assert_eq!(
                card.right() - delete.right(),
                card.bottom() - delete.bottom()
            );
        }
    }

    fn account_test_app_with_mode(config: AppConfig, settings_window_mode: bool) -> AutoLoginApp {
        let (worker_tx, _worker_rx) = tokio_channel(8);
        let (_worker_event_tx, worker_event_rx) = tokio_channel(8);
        let (_tray_tx, tray_rx) = channel();
        AutoLoginApp::new(
            worker_tx,
            WorkerInvalidator::new().pause_latch(),
            tray_rx,
            worker_event_rx,
            config,
            settings_window_mode,
            crate::models::Tab::Accounts,
        )
    }

    fn clean_toggle_outcome(config: &AppConfig, enabled: bool) -> ToggleAccountOutcome {
        let mut config = config.clone();
        config.accounts[0].enabled = enabled;
        ToggleAccountOutcome {
            config,
            config_durability_warning: false,
            journal_cleanup_warning: false,
        }
    }

    fn clean_toggle_completion(config: &AppConfig, enabled: bool) -> AccountToggleCompletion {
        AccountToggleCompletion::Finished(AccountToggleJobResult {
            config: clean_toggle_outcome(config, enabled).config,
            status: None,
            applied: true,
            failed_intent: None,
            recovery_pending: false,
            recovery_signal_confirmed: true,
            blocked_reason: None,
        })
    }

    fn pending_toggle(
        base_config: AppConfig,
        requested_enabled: bool,
        completion: AccountToggleCompletion,
    ) -> PendingAccountToggle {
        let account_id = base_config.accounts[0].id.clone();
        let (sender, receiver) = sync_channel(1);
        sender.send(completion).unwrap();
        let (intent_sender, _intent_receiver) = sync_channel(1);
        PendingAccountToggle {
            receiver,
            base_config,
            intent_sender,
            displayed_intents: vec![AccountToggleIntent {
                sequence: 1,
                account_id,
                enabled: requested_enabled,
            }],
            deferred_local_sync_required: false,
            deferred_refresh_passwords_required: false,
        }
    }

    fn clean_toggle_batch(config: &AppConfig, enabled: bool) -> AccountToggleBatchResult {
        AccountToggleBatchResult {
            config: clean_toggle_outcome(config, enabled).config,
            status: None,
            applied: true,
            failed_intent: None,
            config_durability_warning: false,
            journal_cleanup_warning: false,
        }
    }

    fn failed_toggle_batch(config: &AppConfig, status: &str) -> AccountToggleBatchResult {
        AccountToggleBatchResult {
            config: config.clone(),
            status: Some(status.to_string()),
            applied: false,
            failed_intent: None,
            config_durability_warning: false,
            journal_cleanup_warning: false,
        }
    }

    #[test]
    fn blocked_toggle_begin_runs_off_the_ui_owner_thread() {
        let config = config_with_account(true);
        let mut app = account_test_app(config.clone());
        let guard = app
            .reserve_background_settings_mutation_with_cancel(|| Ok(()))
            .expect("test mutation must be reserved");
        let (begin_started_tx, begin_started_rx) = channel();
        let (release_begin_tx, release_begin_rx) = channel();
        let owner_thread = std::thread::current().id();
        let outcome = clean_toggle_batch(&config, false);

        let receiver = submit_account_toggle_worker(
            app.background_mutation_executor().unwrap(),
            move || {
                run_account_toggle_job(
                    guard,
                    true,
                    move || {
                        begin_started_tx.send(std::thread::current().id()).unwrap();
                        release_begin_rx.recv().unwrap();
                        Ok(())
                    },
                    || Ok(()),
                    || true,
                    move || outcome,
                    || Ok(()),
                )
            },
            egui::Context::default(),
        )
        .expect("account toggle worker must start");

        let worker_thread = begin_started_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("background begin must start");
        assert_ne!(worker_thread, owner_thread);
        assert!(matches!(receiver.try_recv(), Err(TryRecvError::Empty)));

        release_begin_tx.send(()).unwrap();
        assert!(matches!(
            receiver.recv_timeout(Duration::from_secs(1)),
            Ok(AccountToggleCompletion::Finished(_))
        ));
    }

    #[test]
    fn clean_toggle_rejection_cancels_once_without_reload_or_recovery_signal() {
        let config = config_with_account(true);
        let mut app = account_test_app(config.clone());
        let cancel_count = Arc::new(AtomicUsize::new(0));
        let count_for_cancel = cancel_count.clone();
        let guard = app
            .reserve_background_settings_mutation_with_cancel(move || {
                count_for_cancel.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .unwrap();

        let completion = run_account_toggle_job(
            guard,
            true,
            || Ok(()),
            || -> anyhow::Result<()> { panic!("a rejected update must not reload") },
            || true,
            || failed_toggle_batch(&config, "Failed to update account"),
            || -> anyhow::Result<()> { panic!("a clean rejection must not signal recovery") },
        );

        let AccountToggleCompletion::Finished(result) = completion else {
            panic!("begin unexpectedly failed");
        };
        assert_eq!(cancel_count.load(Ordering::SeqCst), 1);
        assert!(!result.applied);
        assert!(!result.recovery_pending);
        assert_eq!(result.config, config);
        assert_eq!(result.status.as_deref(), Some("Failed to update account"));
        assert!(result.blocked_reason.is_none());
    }

    #[test]
    fn ambiguous_toggle_failure_is_fail_closed_and_signals_recovery() {
        let config = config_with_account(true);
        let mut app = account_test_app(config.clone());
        let cancel_count = Arc::new(AtomicUsize::new(0));
        let count_for_cancel = cancel_count.clone();
        let signal_count = Arc::new(AtomicUsize::new(0));
        let count_for_signal = signal_count.clone();
        let guard = app
            .reserve_background_settings_mutation_with_cancel(move || {
                count_for_cancel.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .unwrap();

        let completion = run_account_toggle_job(
            guard,
            true,
            || Ok(()),
            || -> anyhow::Result<()> { panic!("recovery-pending update must not reload") },
            || false,
            || failed_toggle_batch(&config, "Account update durability is ambiguous"),
            move || {
                count_for_signal.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        );

        let AccountToggleCompletion::Finished(result) = completion else {
            panic!("begin unexpectedly failed");
        };
        assert_eq!(cancel_count.load(Ordering::SeqCst), 0);
        assert_eq!(signal_count.load(Ordering::SeqCst), 1);
        assert!(!result.applied);
        assert!(result.recovery_pending);
        assert!(result.recovery_signal_confirmed);
        assert_eq!(
            result.blocked_reason.as_deref(),
            Some(CONFIG_MUTATION_RECOVERY_REASON)
        );
    }

    #[test]
    fn unconfirmed_recovery_signal_is_retried_by_the_ui_owner() {
        let config = config_with_account(true);
        let mut app = account_test_app_with_mode(config.clone(), true);
        app.pending_account_toggle = Some(pending_toggle(
            config.clone(),
            false,
            AccountToggleCompletion::Finished(AccountToggleJobResult {
                config,
                status: Some("Account update durability is ambiguous".to_string()),
                applied: false,
                failed_intent: None,
                recovery_pending: true,
                recovery_signal_confirmed: false,
                blocked_reason: Some(CONFIG_MUTATION_RECOVERY_REASON.to_string()),
            }),
        ));
        let recovery_count = Cell::new(0);

        poll_background_account_toggle_with(
            &mut app,
            &egui::Context::default(),
            |_, _, _, _| panic!("a recovery-pending update must not start a settings save"),
            |_, _, _, _| panic!("a recovery-pending update must not start a successor"),
            |app, _ctx| {
                recovery_count.set(recovery_count.get() + 1);
                app.apply_background_storage_recovery_block();
            },
        );

        assert_eq!(recovery_count.get(), 1);
        assert!(!app.account_mutations_ready());
    }

    #[test]
    fn clean_toggle_success_reloads_once_without_success_status() {
        let config = config_with_account(true);
        let mut app = account_test_app(config.clone());
        let guard = app
            .reserve_background_settings_mutation_with_cancel(|| Ok(()))
            .unwrap();
        let reload_count = Arc::new(AtomicUsize::new(0));
        let count_for_reload = reload_count.clone();
        let outcome = clean_toggle_batch(&config, false);

        let completion = run_account_toggle_job(
            guard,
            true,
            || Ok(()),
            move || {
                count_for_reload.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            || true,
            move || outcome,
            || -> anyhow::Result<()> { panic!("clean update must not signal recovery") },
        );

        let AccountToggleCompletion::Finished(result) = completion else {
            panic!("begin unexpectedly failed");
        };
        assert_eq!(reload_count.load(Ordering::SeqCst), 1);
        assert!(result.applied);
        assert!(!result.config.accounts[0].enabled);
        assert!(result.status.is_none());
        assert!(result.blocked_reason.is_none());
    }

    #[test]
    fn pending_toggle_renders_requested_value_without_mutating_base_config() {
        let config = config_with_account(true);
        let pending = PendingAccountToggle::inert_for_test(config.clone());

        assert!(config.accounts[0].enabled);
        assert_eq!(
            pending.displayed_enabled(&config.accounts[0]),
            Some((1, false))
        );
        assert_eq!(pending.base_config, config);
    }

    #[test]
    fn duplicate_email_validation_uses_projected_toggle_state() {
        let mut config = config_with_account(true);
        let mut duplicate = Account::new("USER@example.com");
        duplicate.id = "account-2".to_string();
        duplicate.has_saved_password = true;
        duplicate.enabled = false;
        config.accounts.push(duplicate);
        let mut app = account_test_app(config.clone());

        assert!(projected_enabled_email_conflict(
            &app,
            "account-2",
            "user@example.com"
        ));

        app.pending_account_toggle = Some(PendingAccountToggle::inert_for_test(config));

        assert!(!projected_enabled_email_conflict(
            &app,
            "account-2",
            "user@example.com"
        ));
    }

    #[test]
    fn failed_executor_submission_reverts_intent_and_disables_mutations_without_retry() {
        let config = config_with_account(true);
        let mut app = account_test_app(config.clone());
        app.queued_account_toggles.push(AccountToggleIntent {
            sequence: 1,
            account_id: config.accounts[0].id.clone(),
            enabled: false,
        });
        let ctx = egui::Context::default();

        let started = start_queued_background_account_toggle_with_spawner(
            &mut app,
            &ctx,
            false,
            false,
            |job, _| {
                drop(job);
                Err(std::io::Error::other("synthetic submission failure"))
            },
        );

        assert!(!started);
        assert!(app.pending_account_toggle.is_none());
        assert!(app.queued_account_toggles.is_empty());
        assert!(app.account_toggle_start_retry_at.is_none());
        assert!(app.config.accounts[0].enabled);
        assert!(!app.account_mutations_ready());
        assert!(app.settings_save_fail_closed_reason().is_some());
        assert!(app.status_message.is_none());
        assert!(app.account_toggle_failure_status_sequence.is_none());
    }

    #[test]
    fn rapid_toggle_away_and_back_coalesces_without_a_durable_write() {
        let config = config_with_account(true);
        let account_id = config.accounts[0].id.clone();
        let (intent_sender, intent_receiver) = channel();
        intent_sender
            .send(AccountToggleIntent {
                sequence: 2,
                account_id: account_id.clone(),
                enabled: true,
            })
            .unwrap();
        drop(intent_sender);
        let transaction_count = Cell::new(0);

        let result = run_account_toggle_batch(
            config.clone(),
            vec![AccountToggleIntent {
                sequence: 1,
                account_id,
                enabled: false,
            }],
            intent_receiver,
            Duration::ZERO,
            Duration::ZERO,
            |_, _, _| {
                transaction_count.set(transaction_count.get() + 1);
                panic!("a coalesced no-op must not touch durable storage")
            },
        );

        assert!(!result.applied);
        assert_eq!(result.config, config);
        assert_eq!(transaction_count.get(), 0);
        assert!(result.status.is_none());
    }

    #[test]
    fn save_barrier_preserves_off_and_on_as_separate_toggle_segments() {
        let config = config_with_account(true);
        let account = config.accounts[0].clone();
        let account_id = account.id.clone();
        let mut app = account_test_app(config);

        record_queued_account_toggle_intent(
            &mut app,
            AccountToggleIntent {
                sequence: 1,
                account_id: account_id.clone(),
                enabled: false,
            },
        );
        app.queued_account_transactions
            .push_back(AccountTransactionIntent::Save {
                sequence: 2,
                original: Some(Box::new(account.clone())),
                account,
                password: None,
            });
        record_queued_account_toggle_intent(
            &mut app,
            AccountToggleIntent {
                sequence: 3,
                account_id,
                enabled: true,
            },
        );

        assert_eq!(
            app.queued_account_toggles
                .iter()
                .map(|intent| (intent.sequence, intent.enabled))
                .collect::<Vec<_>>(),
            vec![(1, false), (3, true)]
        );
        assert_eq!(
            app.queued_account_transactions
                .front()
                .map(AccountTransactionIntent::sequence),
            Some(2)
        );
    }

    #[test]
    fn queued_password_save_does_not_reject_a_following_enable_click() {
        let mut config = config_with_account(false);
        config.accounts[0].enabled = false;
        let account = config.accounts[0].clone();
        let account_id = account.id.clone();
        let mut app = account_test_app(config);
        app.status_message = None;
        app.next_account_toggle_intent_sequence = 1;
        app.queued_account_transactions
            .push_back(AccountTransactionIntent::Save {
                sequence: 1,
                account: account.clone(),
                original: Some(Box::new(account.clone())),
                password: Some(zeroize::Zeroizing::new("queued password".to_string())),
            });
        app.pending_settings_save =
            Some(crate::ui::settings::PendingSettingsSave::inert_for_test());

        assert_eq!(
            eager_account_toggle_validation_error(&app, &account, true),
            None
        );
        request_background_account_toggle(
            &mut app,
            &egui::Context::default(),
            account_id.clone(),
            true,
        );

        assert_eq!(app.queued_account_transactions.len(), 1);
        assert_eq!(app.queued_account_toggles.len(), 1);
        assert_eq!(app.queued_account_toggles[0].account_id, account_id);
        assert!(app.queued_account_toggles[0].enabled);
        assert!(app.status_message.is_none());
    }

    #[test]
    fn worker_revalidates_password_before_enabling_an_account() {
        let config = config_with_account(false);
        let account = &config.accounts[0];

        assert_eq!(
            validate_authoritative_account_toggle(&config, account, true),
            Err("Password is required before enabling this account".to_string())
        );
        assert_eq!(
            validate_authoritative_account_toggle(&config, account, false),
            Ok(())
        );
    }

    #[test]
    fn clean_local_noop_and_failure_release_authoritative_config_on_original_epoch() {
        for (requested_enabled, failed_intent) in [
            (true, None),
            (
                false,
                Some(AccountToggleIntent {
                    sequence: 1,
                    account_id: "account-1".to_string(),
                    enabled: false,
                }),
            ),
        ] {
            let config = config_with_account(true);
            let (worker_tx, mut worker_rx) = tokio_channel(8);
            let (_worker_event_tx, worker_event_rx) = tokio_channel(8);
            let (_tray_tx, tray_rx) = channel();
            let pause_latch = WorkerInvalidator::new().pause_latch();
            let mut app = AutoLoginApp::new(
                worker_tx,
                pause_latch.clone(),
                tray_rx,
                worker_event_rx,
                config.clone(),
                false,
                crate::models::Tab::Accounts,
            );
            let begin = app.prepare_background_settings_mutation_begin();
            let pause_epoch = pause_latch.current_epoch();
            drop(begin);
            let completion = AccountToggleCompletion::Finished(AccountToggleJobResult {
                config: config.clone(),
                status: failed_intent
                    .as_ref()
                    .map(|_| "Failed to update account".to_string()),
                applied: false,
                failed_intent,
                recovery_pending: false,
                recovery_signal_confirmed: true,
                blocked_reason: None,
            });
            app.pending_account_toggle = Some(pending_toggle(
                config.clone(),
                requested_enabled,
                completion,
            ));

            poll_background_account_toggle_with(
                &mut app,
                &egui::Context::default(),
                |app, _, _, _| {
                    assert_eq!(app.settings_draft, app.config.settings);
                    false
                },
                |app, _, _, _| {
                    assert!(app.queued_account_toggles.is_empty());
                    false
                },
                |_, _| panic!("a clean result must not enter recovery"),
            );

            match worker_rx.try_recv().expect("one final release is required") {
                WorkerCommand::ApplyConfigAndReleasePause {
                    settings,
                    accounts,
                    pause_epoch: released_epoch,
                    ..
                } => {
                    assert_eq!(released_epoch, pause_epoch);
                    assert_eq!(settings, config.settings);
                    assert_eq!(accounts, config.accounts);
                }
                other => panic!("expected one authoritative config release, got {other:?}"),
            }
            assert!(worker_rx.try_recv().is_err());
        }
    }

    #[test]
    fn continuous_intents_cannot_postpone_the_first_transaction_indefinitely() {
        let config = config_with_account(true);
        let account_id = config.accounts[0].id.clone();
        let (intent_sender, intent_receiver) = channel();
        let transaction_started = Arc::new(AtomicBool::new(false));
        let producer_saw_transaction = transaction_started.clone();
        let producer_account_id = account_id.clone();
        let producer = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(2);
            let mut sequence = 2;
            while !producer_saw_transaction.load(Ordering::SeqCst) {
                if Instant::now() >= deadline {
                    return false;
                }
                if intent_sender
                    .send(AccountToggleIntent {
                        sequence,
                        account_id: producer_account_id.clone(),
                        enabled: false,
                    })
                    .is_err()
                {
                    return false;
                }
                sequence += 1;
                std::thread::sleep(Duration::from_millis(2));
            }
            true
        });
        let transaction_started_in_worker = transaction_started.clone();

        let result = run_account_toggle_batch(
            config,
            vec![AccountToggleIntent {
                sequence: 1,
                account_id,
                enabled: false,
            }],
            intent_receiver,
            Duration::from_millis(20),
            Duration::from_millis(60),
            |current, index, intent| {
                transaction_started_in_worker.store(true, Ordering::SeqCst);
                let mut next = current.clone();
                next.accounts[index].enabled = intent.enabled;
                Ok(ToggleAccountOutcome {
                    config: next,
                    config_durability_warning: false,
                    journal_cleanup_warning: false,
                })
            },
        );

        assert!(producer.join().unwrap());
        assert!(result.applied);
        assert!(!result.config.accounts[0].enabled);
    }

    #[test]
    fn toggles_for_different_accounts_are_serialized_in_one_batch() {
        let mut config = config_with_account(true);
        let mut second = Account::new("second@example.com");
        second.id = "account-2".to_string();
        second.has_saved_password = true;
        config.accounts.push(second);
        let (intent_sender, intent_receiver) = channel::<AccountToggleIntent>();
        drop(intent_sender);
        let applied_ids = RefCell::new(Vec::new());

        let result = run_account_toggle_batch(
            config.clone(),
            vec![
                AccountToggleIntent {
                    sequence: 1,
                    account_id: "account-1".to_string(),
                    enabled: false,
                },
                AccountToggleIntent {
                    sequence: 2,
                    account_id: "account-2".to_string(),
                    enabled: false,
                },
            ],
            intent_receiver,
            Duration::ZERO,
            Duration::ZERO,
            |current, index, intent| {
                applied_ids.borrow_mut().push(intent.account_id.clone());
                let mut next = current.clone();
                next.accounts[index].enabled = intent.enabled;
                Ok(ToggleAccountOutcome {
                    config: next,
                    config_durability_warning: false,
                    journal_cleanup_warning: false,
                })
            },
        );

        assert!(result.applied);
        assert_eq!(
            applied_ids.into_inner(),
            vec!["account-1".to_string(), "account-2".to_string()]
        );
        assert!(result
            .config
            .accounts
            .iter()
            .all(|account| !account.enabled));
    }

    #[test]
    fn newer_visible_intent_starts_one_successor_after_active_completion() {
        let config = config_with_account(true);
        let account_id = config.accounts[0].id.clone();
        let mut pending = pending_toggle(
            config.clone(),
            false,
            clean_toggle_completion(&config, false),
        );
        pending.record_intent(AccountToggleIntent {
            sequence: 2,
            account_id,
            enabled: true,
        });
        let mut app = account_test_app_with_mode(config, true);
        app.pending_account_toggle = Some(pending);
        let successor_count = Cell::new(0);

        poll_background_account_toggle_with(
            &mut app,
            &egui::Context::default(),
            |_, _, _, _| panic!("a queued account successor must run before settings"),
            |app, _, local_sync_required, refresh_passwords_required| {
                successor_count.set(successor_count.get() + 1);
                assert!(!local_sync_required);
                assert!(!refresh_passwords_required);
                assert_eq!(app.queued_account_toggles.len(), 1);
                assert!(app.queued_account_toggles[0].enabled);
                true
            },
            |_, _| panic!("a clean completion must not enter recovery"),
        );

        assert_eq!(successor_count.get(), 1);
        assert!(!app.config.accounts[0].enabled);
    }

    #[test]
    fn clean_failed_intent_is_not_retried_without_a_newer_click() {
        let config = config_with_account(true);
        let failed_intent = AccountToggleIntent {
            sequence: 1,
            account_id: config.accounts[0].id.clone(),
            enabled: false,
        };
        let completion = AccountToggleCompletion::Finished(AccountToggleJobResult {
            config: config.clone(),
            status: Some("Failed to update account".to_string()),
            applied: false,
            failed_intent: Some(failed_intent),
            recovery_pending: false,
            recovery_signal_confirmed: true,
            blocked_reason: None,
        });
        let mut app = account_test_app_with_mode(config.clone(), true);
        app.pending_account_toggle = Some(pending_toggle(config, false, completion));

        poll_background_account_toggle_with(
            &mut app,
            &egui::Context::default(),
            |app, _, _, _| {
                assert_eq!(app.settings_draft, app.config.settings);
                false
            },
            |app, _, _, _| {
                assert!(app.queued_account_toggles.is_empty());
                false
            },
            |_, _| panic!("a clean rejection must not enter recovery"),
        );

        assert!(app.queued_account_toggles.is_empty());
        assert!(app.config.accounts[0].enabled);
    }

    #[test]
    fn newer_explicit_retry_survives_a_clean_failure_of_the_same_target() {
        let config = config_with_account(true);
        let account_id = config.accounts[0].id.clone();
        let failed_intent = AccountToggleIntent {
            sequence: 1,
            account_id: account_id.clone(),
            enabled: false,
        };
        let completion = AccountToggleCompletion::Finished(AccountToggleJobResult {
            config: config.clone(),
            status: Some("Failed to update account".to_string()),
            applied: false,
            failed_intent: Some(failed_intent),
            recovery_pending: false,
            recovery_signal_confirmed: true,
            blocked_reason: None,
        });
        let mut pending = pending_toggle(config.clone(), false, completion);
        pending.record_intent(AccountToggleIntent {
            sequence: 2,
            account_id: account_id.clone(),
            enabled: true,
        });
        pending.record_intent(AccountToggleIntent {
            sequence: 3,
            account_id,
            enabled: false,
        });
        let mut app = account_test_app_with_mode(config, true);
        app.status_message = None;
        app.pending_account_toggle = Some(pending);
        let successor_count = Cell::new(0);

        poll_background_account_toggle_with(
            &mut app,
            &egui::Context::default(),
            |_, _, _, _| panic!("an explicit account retry must run before settings"),
            |app, _, _, _| {
                successor_count.set(successor_count.get() + 1);
                assert_eq!(app.queued_account_toggles.len(), 1);
                assert_eq!(app.queued_account_toggles[0].sequence, 3);
                assert!(!app.queued_account_toggles[0].enabled);
                true
            },
            |_, _| panic!("a clean rejection must not enter recovery"),
        );

        assert_eq!(successor_count.get(), 1);
        assert!(app.config.accounts[0].enabled);
        assert!(app.status_message.is_none());
        assert!(app.account_toggle_failure_status_sequence.is_none());
    }

    #[test]
    fn settings_change_queued_during_toggle_starts_after_clean_completion() {
        let mut config = config_with_account(true);
        config.settings.start_minimized = false;
        let mut app = account_test_app_with_mode(config.clone(), true);
        app.settings_draft.start_minimized = true;
        app.pending_account_toggle = Some(pending_toggle(
            config.clone(),
            false,
            clean_toggle_completion(&config, false),
        ));
        let follow_up_count = Cell::new(0);

        poll_background_account_toggle_with(
            &mut app,
            &egui::Context::default(),
            |app, _ctx, local_sync_required, refresh_passwords_required| {
                follow_up_count.set(follow_up_count.get() + 1);
                assert!(!local_sync_required);
                assert!(!refresh_passwords_required);
                assert!(!app.config.accounts[0].enabled);
                assert!(app.settings_draft.start_minimized);
                true
            },
            |app, _, _, _| {
                assert!(app.queued_account_toggles.is_empty());
                false
            },
            |_, _| panic!("a clean completion must not enter recovery"),
        );

        assert_eq!(follow_up_count.get(), 1);
        assert!(app.settings_draft.start_minimized);
        assert!(app.pending_account_toggle.is_none());
    }

    #[test]
    fn toggle_completion_is_applied_after_switching_to_settings_tab() {
        let config = config_with_account(true);
        let mut app = account_test_app_with_mode(config.clone(), true);
        app.selected_tab = Tab::Settings;
        app.status_message = Some(("Existing warning".to_string(), 8.0));
        app.pending_account_toggle = Some(pending_toggle(
            config.clone(),
            false,
            clean_toggle_completion(&config, false),
        ));
        let follow_up_count = Cell::new(0);

        poll_background_account_toggle_with(
            &mut app,
            &egui::Context::default(),
            |app, _ctx, local_sync_required, refresh_passwords_required| {
                follow_up_count.set(follow_up_count.get() + 1);
                assert!(!local_sync_required);
                assert!(!refresh_passwords_required);
                assert_eq!(app.settings_draft, app.config.settings);
                false
            },
            |app, _, _, _| {
                assert!(app.queued_account_toggles.is_empty());
                false
            },
            |_, _| panic!("a clean completion must not enter recovery"),
        );

        assert_eq!(app.selected_tab, Tab::Settings);
        assert!(!app.config.accounts[0].enabled);
        assert_eq!(follow_up_count.get(), 1);
        assert_eq!(
            app.status_message
                .as_ref()
                .map(|(message, _)| message.as_str()),
            Some("Existing warning")
        );
    }

    #[test]
    fn disconnected_toggle_preserves_queued_settings_and_enters_recovery() {
        let config = config_with_account(true);
        let mut app = account_test_app_with_mode(config.clone(), true);
        app.settings_draft.start_minimized = true;
        let queued_settings = app.settings_draft.clone();
        let account_id = config.accounts[0].id.clone();
        let (sender, receiver) = sync_channel(1);
        drop(sender);
        let (intent_sender, _intent_receiver) = sync_channel(1);
        app.pending_account_toggle = Some(PendingAccountToggle {
            receiver,
            base_config: config,
            intent_sender,
            displayed_intents: vec![AccountToggleIntent {
                sequence: 1,
                account_id,
                enabled: false,
            }],
            deferred_local_sync_required: false,
            deferred_refresh_passwords_required: false,
        });
        let recovery_count = Cell::new(0);

        poll_background_account_toggle_with(
            &mut app,
            &egui::Context::default(),
            |_, _, _, _| panic!("a disconnected update must not start a settings save"),
            |_, _, _, _| panic!("a disconnected update must not start a successor"),
            |app, _ctx| {
                recovery_count.set(recovery_count.get() + 1);
                app.apply_background_storage_recovery_block();
            },
        );

        assert_eq!(recovery_count.get(), 1);
        assert_eq!(app.settings_draft, queued_settings);
        assert_eq!(
            app.config_mutations_disabled_reason(),
            Some(ACCOUNT_TOGGLE_JOB_DISCONNECTED_REASON)
        );
        assert!(!app.account_mutations_ready());
    }

    #[test]
    fn stale_toggle_completion_keeps_current_config_and_enters_recovery() {
        let config = config_with_account(true);
        let mut app = account_test_app_with_mode(config.clone(), true);
        app.pending_account_toggle = Some(pending_toggle(
            config.clone(),
            false,
            clean_toggle_completion(&config, false),
        ));
        app.config.accounts[0].username = "newer@example.com".to_string();
        app.settings_draft.start_minimized = true;
        let queued_settings = app.settings_draft.clone();
        let recovery_count = Cell::new(0);

        poll_background_account_toggle_with(
            &mut app,
            &egui::Context::default(),
            |_, _, _, _| panic!("a stale completion must not start a settings save"),
            |_, _, _, _| panic!("a stale completion must not start a successor"),
            |app, _ctx| {
                recovery_count.set(recovery_count.get() + 1);
                app.apply_background_storage_recovery_block();
            },
        );

        assert_eq!(recovery_count.get(), 1);
        assert_eq!(app.config.accounts[0].username, "newer@example.com");
        assert!(app.config.accounts[0].enabled);
        assert_eq!(app.settings_draft, queued_settings);
        assert_eq!(
            app.config_mutations_disabled_reason(),
            Some(ACCOUNT_TOGGLE_JOB_DISCONNECTED_REASON)
        );
    }

    #[test]
    fn pending_toggle_keeps_every_account_control_interactive_but_serializes_durable_commits() {
        let config = config_with_account(true);
        let mut app = account_test_app(config.clone());
        app.pending_account_toggle = Some(PendingAccountToggle::inert_for_test(config));
        let availability = account_control_availability(&app);

        assert!(app.account_mutations_ready());
        assert!(app.account_transaction_ready());
        assert!(app.settings_mutations_disabled_reason().is_none());
        assert!(availability.toggle_controls_ready);
        assert!(availability.launch_controls_ready);
        assert!(availability.transaction_controls_ready);
        assert!(availability.transaction_disabled_reason.is_none());
        assert!(app
            .reserve_background_settings_mutation_with_cancel(|| Ok(()))
            .is_none());
    }

    #[test]
    fn pending_settings_save_keeps_every_account_control_interactive() {
        let config = config_with_account(true);
        let mut app = account_test_app(config);
        app.pending_settings_save =
            Some(crate::ui::settings::PendingSettingsSave::inert_for_test());

        let availability = account_control_availability(&app);

        assert!(availability.toggle_controls_ready);
        assert!(availability.launch_controls_ready);
        assert!(availability.transaction_controls_ready);
        assert!(availability.transaction_disabled_reason.is_none());
        assert!(app.settings_mutations_disabled_reason().is_none());
    }

    #[test]
    fn fail_closed_state_disables_every_account_control_with_the_actual_reason() {
        let app = account_test_app(config_with_account(true)).with_storage_recovery_state(false);

        let availability = account_control_availability(&app);

        assert!(!availability.toggle_controls_ready);
        assert!(!availability.transaction_controls_ready);
        assert_eq!(
            availability.transaction_disabled_reason.as_deref(),
            Some(CONFIG_MUTATION_RECOVERY_REASON)
        );
    }

    #[test]
    fn account_toggle_journals_before_config_and_clears_only_after_durable_save() {
        let config = config_with_account(true);
        let events = RefCell::new(Vec::new());

        let outcome = toggle_account_transaction(
            &config,
            0,
            false,
            |before, after, use_keyring| {
                assert_eq!(Some(before), config.accounts.first());
                assert!(!after.enabled);
                assert!(use_keyring);
                events.borrow_mut().push("journal");
                Ok(())
            },
            |before, after, use_keyring| {
                assert_eq!(Some(before), config.accounts.first());
                assert!(!after.enabled);
                assert!(use_keyring);
                events.borrow_mut().push("commit_journal");
                Ok(())
            },
            |next| {
                assert!(!next.accounts[0].enabled);
                events.borrow_mut().push("save_config");
                Ok(())
            },
            || {
                events.borrow_mut().push("clear_journal");
                Ok(())
            },
        )
        .unwrap();

        assert!(!outcome.config.accounts[0].enabled);
        assert!(!outcome.config_durability_warning);
        assert!(!outcome.journal_cleanup_warning);
        assert_eq!(
            events.into_inner(),
            vec!["journal", "commit_journal", "save_config", "clear_journal"]
        );
    }

    #[test]
    fn account_toggle_keeps_forward_journal_when_config_durability_is_unconfirmed() {
        let config = config_with_account(true);
        let events = RefCell::new(Vec::new());

        let outcome = toggle_account_transaction(
            &config,
            0,
            false,
            |_, _, _| {
                events.borrow_mut().push("journal");
                Ok(())
            },
            |_, _, _| {
                events.borrow_mut().push("commit_journal");
                Ok(())
            },
            |_| {
                events.borrow_mut().push("save_config");
                Err(committed_config_write_test_error())
            },
            || -> anyhow::Result<()> {
                panic!("an unconfirmed config commit must retain its recovery journal")
            },
        )
        .unwrap();

        assert!(!outcome.config.accounts[0].enabled);
        assert!(outcome.config_durability_warning);
        assert!(!outcome.journal_cleanup_warning);
        assert_eq!(
            events.into_inner(),
            vec!["journal", "commit_journal", "save_config"]
        );
    }

    #[test]
    fn account_toggle_does_not_save_when_an_older_recovery_journal_exists() {
        let config = config_with_account(true);
        let error = toggle_account_transaction(
            &config,
            0,
            false,
            |_, _, _| anyhow::bail!("pending storage operation is already in progress"),
            |_, _, _| -> anyhow::Result<()> { panic!("intent must not be committed") },
            |_| -> anyhow::Result<()> { panic!("config must remain unchanged") },
            || -> anyhow::Result<()> { panic!("an older journal must not be cleared") },
        )
        .unwrap_err();

        assert!(error.contains("Failed to prepare"));
        assert!(config.accounts[0].enabled);
    }

    #[test]
    fn account_toggle_cancels_prepared_journal_when_intent_commit_fails() {
        let config = config_with_account(true);
        let events = RefCell::new(Vec::new());
        let error = toggle_account_transaction(
            &config,
            0,
            false,
            |_, _, _| {
                events.borrow_mut().push("journal");
                Ok(())
            },
            |_, _, _| {
                events.borrow_mut().push("commit_journal");
                anyhow::bail!("intent commit failed")
            },
            |_| -> anyhow::Result<()> { panic!("config must remain unchanged") },
            || {
                events.borrow_mut().push("clear_journal");
                Ok(())
            },
        )
        .unwrap_err();

        assert!(error.contains("Failed to commit"));
        assert_eq!(
            events.into_inner(),
            vec!["journal", "commit_journal", "clear_journal"]
        );
    }

    #[test]
    fn account_toggle_retains_ambiguously_committed_intent_without_saving_config() {
        let config = config_with_account(true);
        let events = RefCell::new(Vec::new());
        let error = toggle_account_transaction(
            &config,
            0,
            false,
            |_, _, _| {
                events.borrow_mut().push("journal");
                Ok(())
            },
            |_, _, _| {
                events.borrow_mut().push("commit_journal");
                Err(committed_config_write_test_error())
            },
            |_| -> anyhow::Result<()> { panic!("config must wait for recovered intent") },
            || -> anyhow::Result<()> { panic!("ambiguous intent must remain journaled") },
        )
        .unwrap_err();

        assert!(error.contains("durability could not be confirmed"));
        assert_eq!(events.into_inner(), vec!["journal", "commit_journal"]);
    }

    #[test]
    fn delete_account_transaction_aborts_when_journal_prepare_fails() {
        let config = config_with_account(true);
        let events = RefCell::new(Vec::new());

        let error = delete_account_transaction(
            &config,
            &config.accounts[0].id,
            |account, use_keyring| {
                events.borrow_mut().push("journal");
                assert_eq!(account.id, "account-1");
                assert!(use_keyring);
                anyhow::bail!("journal failed")
            },
            |_, _| panic!("failed preparation must not commit deletion intent"),
            |_| {
                events.borrow_mut().push("delete");
                Ok(())
            },
            |_| {
                events.borrow_mut().push("save_config");
                Ok(())
            },
            || {
                events.borrow_mut().push("clear_journal");
                Ok(())
            },
        )
        .unwrap_err();

        assert!(error.contains("Failed to prepare account removal"));
        assert!(!error.contains("journal failed"));
        assert_eq!(events.into_inner(), vec!["journal"]);
    }

    #[test]
    fn delete_account_transaction_keeps_password_when_config_save_fails() {
        let config = config_with_account(true);
        let events = RefCell::new(Vec::new());

        let error = delete_account_transaction(
            &config,
            &config.accounts[0].id,
            |_, _| {
                events.borrow_mut().push("journal");
                Ok(())
            },
            |_, _| {
                events.borrow_mut().push("commit_journal");
                Ok(())
            },
            |_| {
                events.borrow_mut().push("delete");
                Ok(())
            },
            |_| {
                events.borrow_mut().push("save_config");
                anyhow::bail!("config save failed")
            },
            || {
                events.borrow_mut().push("clear_journal");
                Ok(())
            },
        )
        .unwrap_err();

        assert!(error.contains("Failed to save the account removal"));
        assert!(!error.contains("config save failed"));
        assert_eq!(
            events.into_inner(),
            vec!["journal", "commit_journal", "save_config"]
        );
    }

    #[test]
    fn delete_account_transaction_cancels_prepared_journal_when_intent_commit_fails() {
        let config = config_with_account(true);
        let events = RefCell::new(Vec::new());

        let error = delete_account_transaction(
            &config,
            &config.accounts[0].id,
            |_, _| {
                events.borrow_mut().push("journal");
                Ok(())
            },
            |_, _| {
                events.borrow_mut().push("commit_journal");
                anyhow::bail!("intent commit failed")
            },
            |_| panic!("password must remain unchanged"),
            |_| panic!("config must remain unchanged"),
            || {
                events.borrow_mut().push("clear_journal");
                Ok(())
            },
        )
        .unwrap_err();

        assert!(error.contains("Failed to commit the account removal intent"));
        assert!(!error.contains("intent commit failed"));
        assert_eq!(
            events.into_inner(),
            vec!["journal", "commit_journal", "clear_journal"]
        );
    }

    #[test]
    fn delete_account_transaction_retains_ambiguously_committed_intent() {
        let config = config_with_account(true);
        let events = RefCell::new(Vec::new());

        let error = delete_account_transaction(
            &config,
            &config.accounts[0].id,
            |_, _| {
                events.borrow_mut().push("journal");
                Ok(())
            },
            |_, _| {
                events.borrow_mut().push("commit_journal");
                Err(committed_config_write_test_error())
            },
            |_| panic!("password cleanup must wait for recovered intent"),
            |_| panic!("config write must wait for recovered intent"),
            || panic!("ambiguously committed intent must remain journaled"),
        )
        .unwrap_err();

        assert!(error.contains("disk durability could not be confirmed"));
        assert_eq!(events.into_inner(), vec!["journal", "commit_journal"]);
    }

    #[test]
    fn delete_account_transaction_defers_password_cleanup_after_committed_config_warning() {
        let config = config_with_account(true);
        let events = RefCell::new(Vec::new());

        let outcome = delete_account_transaction(
            &config,
            &config.accounts[0].id,
            |_, _| {
                events.borrow_mut().push("journal");
                Ok(())
            },
            |_, _| {
                events.borrow_mut().push("commit_journal");
                Ok(())
            },
            |_| panic!("password cleanup must wait for confirmed config durability"),
            |_| {
                events.borrow_mut().push("save_config_committed");
                Err(crate::storage::committed_config_write_test_error())
            },
            || {
                events.borrow_mut().push("clear_journal");
                Ok(())
            },
        )
        .unwrap();

        assert!(outcome.config.accounts.is_empty());
        assert!(outcome.config_durability_warning);
        assert!(!outcome.password_cleanup_warning);
        assert!(!outcome.journal_cleanup_warning);
        assert_eq!(
            events.into_inner(),
            vec!["journal", "commit_journal", "save_config_committed"]
        );
    }

    #[test]
    fn delete_account_transaction_saves_config_before_password_cleanup() {
        let config = config_with_account(true);
        let events = RefCell::new(Vec::new());

        let outcome = delete_account_transaction(
            &config,
            &config.accounts[0].id,
            |_, _| {
                events.borrow_mut().push("journal");
                Ok(())
            },
            |_, _| {
                events.borrow_mut().push("commit_journal");
                Ok(())
            },
            |_| {
                events.borrow_mut().push("delete");
                Ok(())
            },
            |next_config| {
                events.borrow_mut().push("save_config");
                assert!(next_config.accounts.is_empty());
                Ok(())
            },
            || {
                events.borrow_mut().push("clear_journal");
                Ok(())
            },
        )
        .unwrap();

        assert!(outcome.config.accounts.is_empty());
        assert!(!outcome.password_cleanup_warning);
        assert!(!outcome.journal_cleanup_warning);
        assert_eq!(
            events.into_inner(),
            vec![
                "journal",
                "commit_journal",
                "save_config",
                "delete",
                "clear_journal"
            ]
        );
    }

    #[test]
    fn delete_account_transaction_retains_journal_after_delete_failure() {
        let config = config_with_account(true);
        let events = RefCell::new(Vec::new());

        let outcome = delete_account_transaction(
            &config,
            &config.accounts[0].id,
            |_, _| {
                events.borrow_mut().push("journal");
                Ok(())
            },
            |_, _| {
                events.borrow_mut().push("commit_journal");
                Ok(())
            },
            |_| {
                events.borrow_mut().push("delete");
                anyhow::bail!("delete failed")
            },
            |next_config| {
                events.borrow_mut().push("save_config");
                assert!(next_config.accounts.is_empty());
                Ok(())
            },
            || panic!("journal must remain pending for delete cleanup retry"),
        )
        .unwrap();

        assert!(outcome.config.accounts.is_empty());
        assert!(outcome.password_cleanup_warning);
        assert!(!outcome.journal_cleanup_warning);
        assert_eq!(
            events.into_inner(),
            vec!["journal", "commit_journal", "save_config", "delete"]
        );
    }

    #[test]
    fn delete_account_transaction_surfaces_journal_clear_warning_after_commit() {
        let config = config_with_account(true);
        let events = RefCell::new(Vec::new());

        let outcome = delete_account_transaction(
            &config,
            &config.accounts[0].id,
            |_, _| {
                events.borrow_mut().push("journal");
                Ok(())
            },
            |_, _| {
                events.borrow_mut().push("commit_journal");
                Ok(())
            },
            |_| {
                events.borrow_mut().push("delete");
                Ok(())
            },
            |next_config| {
                events.borrow_mut().push("save_config");
                assert!(next_config.accounts.is_empty());
                Ok(())
            },
            || {
                events.borrow_mut().push("clear_journal");
                anyhow::bail!("clear failed")
            },
        )
        .unwrap();

        assert!(outcome.config.accounts.is_empty());
        assert!(!outcome.password_cleanup_warning);
        assert!(outcome.journal_cleanup_warning);
        assert_eq!(
            events.into_inner(),
            vec![
                "journal",
                "commit_journal",
                "save_config",
                "delete",
                "clear_journal"
            ]
        );
    }

    #[test]
    fn account_saved_status_surfaces_stale_cleanup_warning() {
        let warning = StaleBackendCleanupWarning {
            saved_backend: PasswordStorageBackend::SystemSecureStorage,
            stale_backend: PasswordStorageBackend::EncryptedFallbackFile,
            error_kind: "storage_error",
        };

        let status = account_saved_status(Some(&warning), false, false, false).unwrap();

        assert!(status.contains("Account saved"));
        assert!(status.contains("system secure storage"));
        assert!(status.contains("old encrypted fallback file cleanup is still pending"));
        assert!(status.contains("will retry on next launch"));
        assert!(status.contains("Stored credential changes are blocked"));
        assert!(!status.contains("storage_error"));
    }

    #[test]
    fn account_saved_status_surfaces_key_cleanup_and_durability_without_secrets() {
        let status = account_saved_status(None, true, true, false).unwrap();

        assert!(status.contains("Account saved"));
        assert!(status.contains("fallback encryption-key cleanup is still pending"));
        assert!(status.contains("Disk durability could not be confirmed"));
        assert!(!status.contains("account-1"));
    }

    #[test]
    fn account_saved_status_is_absent_after_clean_save() {
        assert_eq!(account_saved_status(None, false, false, false), None);
    }

    #[test]
    fn account_saved_status_surfaces_recovery_journal_cleanup_warning() {
        let status = account_saved_status(None, false, false, true).unwrap();

        assert!(status.contains("Recovery journal cleanup is still pending"));
        assert!(status.contains("restart before changing stored credentials again"));
    }

    #[test]
    fn account_save_stale_cleanup_warning_retains_journal_for_retry() {
        let cleared = RefCell::new(false);

        assert!(!clear_account_journal_after_terminal_result_with(
            true,
            true,
            || {
                *cleared.borrow_mut() = true;
                Ok(())
            },
        ));

        assert!(!*cleared.borrow());

        assert!(clear_account_journal_after_terminal_result_with(
            true,
            false,
            || {
                *cleared.borrow_mut() = true;
                Ok(())
            },
        ));

        assert!(*cleared.borrow());
    }

    #[test]
    fn account_mutation_sync_never_requests_the_main_window_to_close() {
        let implementation = include_str!("accounts.rs");
        let production = implementation
            .split_once("#[cfg(test)]\nmod tests")
            .expect("accounts test module boundary must exist")
            .0;

        assert!(production.contains("app.refresh_passwords |= refresh_passwords;"));
        assert!(!production.contains("sync_saved_config_to_worker_and_close_settings"));
    }

    #[test]
    fn clean_account_deletion_has_no_redundant_success_status() {
        assert_eq!(account_deletion_status(false, false, false, false), None);

        for flags in [
            (true, false, false, false),
            (false, true, false, false),
            (false, false, true, false),
            (false, false, false, true),
        ] {
            let status = account_deletion_status(flags.0, flags.1, flags.2, flags.3)
                .expect("cleanup warning must remain visible");
            assert!(status.starts_with("Account deleted"));
            assert_ne!(status, "Account deleted");
        }
    }

    #[test]
    fn clean_account_toggle_has_no_redundant_success_status() {
        assert_eq!(account_updated_status(false, false), None);

        let durability = account_updated_status(true, false).unwrap();
        assert!(durability.contains("disk durability could not be confirmed"));

        let journal = account_updated_status(false, true).unwrap();
        assert!(journal.contains("recovery journal cleanup is pending"));

        assert_eq!(account_updated_status(true, true), Some(durability));
    }

    #[test]
    fn account_editor_save_cancel_and_native_close_target_only_the_child() {
        use std::rc::Rc;

        let ctx = egui::Context::default();
        crate::ui::theme::apply(&ctx);
        ctx.set_embed_viewports(false);
        let editor_id = super::account_editor_viewport_id();
        let close_requested = Rc::new(Cell::new(false));
        let events = Rc::new(RefCell::new(Vec::new()));
        let child_frame = Rc::new(RefCell::new(egui::FullOutput::default()));
        egui::Context::set_immediate_viewport_renderer({
            let close_requested = Rc::clone(&close_requested);
            let events = Rc::clone(&events);
            let child_frame = Rc::clone(&child_frame);
            move |ctx, mut viewport| {
                assert_eq!(viewport.ids.this, editor_id);
                assert_eq!(viewport.ids.parent, egui::ViewportId::ROOT);
                let mut input = egui::RawInput {
                    viewport_id: editor_id,
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        viewport.builder.inner_size.unwrap(),
                    )),
                    events: events.take(),
                    ..Default::default()
                };
                let child = input.viewports.entry(editor_id).or_default();
                child.parent = Some(egui::ViewportId::ROOT);
                if close_requested.replace(false) {
                    child.events.push(egui::ViewportEvent::Close);
                }
                *child_frame.borrow_mut() = ctx.run_ui(input, |ui| (viewport.viewport_ui_cb)(ui));
            }
        });
        let config = config_with_account(true);
        #[cfg(target_os = "macos")]
        let config = {
            let mut config = config;
            let account = &mut config.accounts[0];
            account.vm_profile = "Work".into();
            account.vm_target = "Test desktop".into();
            account.reconnect_locked_vm = false;
            account.desktop_shortcut =
                super::DesktopShortcut::new(super::DesktopShortcut::CONTROL, '7');
            config
        };
        let account = config.accounts[0].clone();
        let mut app = account_test_app(config.clone());
        // Hold the mutation queue in memory so no worker touches storage.
        app.pending_account_toggle = Some(PendingAccountToggle::inert_for_test(config));
        let render = |app: &mut AutoLoginApp| {
            ctx.run_ui(Default::default(), |ui| {
                super::show_account_editor(ui.ctx(), app)
            })
        };
        for action in ["Cancel", "Close", "Save"] {
            super::open_account_editor(&ctx, &mut app, account.clone());
            assert_eq!(
                ctx.viewport_for(editor_id, |viewport| viewport.commands.clone()),
                [
                    egui::ViewportCommand::Visible(true),
                    egui::ViewportCommand::Minimized(false),
                    egui::ViewportCommand::Focus,
                ]
            );
            app.temp_password.push_str("test-only");
            let root = render(&mut app);
            assert_eq!(
                root.viewport_output[&editor_id].builder.title.as_deref(),
                Some("Edit Account")
            );
            assert!(visible_text_rects(&root, "Save").is_empty());
            render(&mut app);
            {
                let child = child_frame.borrow();
                let section = visible_text_rects(&child, "SIGN-IN")[0];
                let card = child
                    .shapes
                    .iter()
                    .find_map(|item| match &item.shape {
                        egui::Shape::Rect(card)
                            if card.fill == egui::Color32::WHITE
                                && card.rect.contains_rect(section) =>
                        {
                            Some(card.rect)
                        }
                        _ => None,
                    })
                    .expect("sign-in card");
                let margin = crate::ui::theme::tab_content_frame().total_margin();
                assert_eq!(card.min, egui::pos2(margin.left, margin.top));
                assert_eq!(card.right(), super::ACCOUNT_EDITOR_WIDTH - margin.right);
            }
            #[cfg(target_os = "macos")]
            {
                let rect = visible_text_rects(&child_frame.borrow(), "Clear")[0];
                let reconnect =
                    visible_text_rects(&child_frame.borrow(), "Reconnect when locked")[0];
                assert!(reconnect.bottom() < rect.top());
                events.replace(click(rect.center()));
                render(&mut app);
                assert!(app
                    .editing_account
                    .as_ref()
                    .unwrap()
                    .desktop_shortcut
                    .is_none());
                assert_eq!(
                    app.config.accounts[0].desktop_shortcut,
                    account.desktop_shortcut
                );
            }
            if action == "Close" {
                close_requested.set(true);
            } else {
                let rect = visible_text_rects(&child_frame.borrow(), action)[0];
                events.replace(click(rect.center()));
            }
            if action == "Close" {
                // eframe runs only logic() when the root is fully obscured.
                app.accessibility_status.trusted = true;
                let mut root_input = egui::RawInput::default();
                root_input
                    .viewports
                    .get_mut(&egui::ViewportId::ROOT)
                    .unwrap()
                    .occluded = Some(true);
                let _ = ctx.run_ui(root_input, |ui| {
                    eframe::App::logic(&mut app, ui.ctx(), &mut eframe::Frame::_new_kittest());
                });
            } else {
                render(&mut app);
            }
            assert!(app.editing_account.is_none(), "{action}");
            assert!(app.temp_password.is_empty());
            assert!(!app.show_password);
            assert_eq!(
                app.queued_account_transactions.len(),
                usize::from(action == "Save")
            );
            #[cfg(target_os = "macos")]
            if let Some(AccountTransactionIntent::Save { account, .. }) =
                app.queued_account_transactions.front()
            {
                assert!(account.desktop_shortcut.is_none());
            }
            let root = render(&mut app);
            assert!(!root.viewport_output.contains_key(&editor_id));
            assert!(!root.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .contains(&egui::ViewportCommand::Close));
        }
    }

    #[test]
    fn stale_edits_are_rejected_before_taking_the_password_and_after_queueing() {
        let ctx = egui::Context::default();
        let mut config = config_with_account(true);
        config.accounts.push(Account::new("other@example.test"));
        let saved = config.accounts[0].clone();
        let mut draft = saved.clone();
        draft.username = "draft@example.test".into();
        let mut app = account_test_app(config.clone());
        app.pending_account_transaction = Some(super::PendingAccountTransaction::inert_for_test(
            config.clone(),
        ));
        super::open_account_editor(&ctx, &mut app, saved.clone());
        app.temp_password.push_str("fixture");
        app.config.accounts[0].username = "already-saved@example.test".into();
        let stale = "This account changed. Reopen the editor.";
        assert_eq!(
            super::save_edited_account(&mut app, &ctx, &draft).unwrap_err(),
            stale
        );
        assert_eq!(app.temp_password.as_str(), "fixture");
        assert!(app.queued_account_transactions.is_empty());

        app.config.accounts.remove(0);
        assert_eq!(
            super::save_edited_account(&mut app, &ctx, &draft).unwrap_err(),
            "Account no longer exists"
        );
        assert!(app.queued_account_transactions.is_empty());

        // Independent preferences, another account, and this row's enabled
        // switch can change while the editor is open.
        app.config = config;
        app.config.settings.auto_start = !app.config.settings.auto_start;
        app.config.accounts[1].username = "other-changed@example.test".into();
        app.config.accounts[0].enabled = !saved.enabled;
        super::save_edited_account(&mut app, &ctx, &draft).unwrap();
        let queued = app.queued_account_transactions.pop_front().unwrap();
        assert!(app.temp_password.is_empty());
        app.config.accounts[0].username = "earlier-queued-save@example.test".into();
        let authoritative = app.config.clone();
        let result = super::execute_account_transaction(authoritative.clone(), queued);
        assert!(!result.applied && !result.recovery_pending);
        assert_eq!(result.config, authoritative);
        assert_eq!(result.status.as_deref(), Some(stale));
    }

    #[test]
    fn editor_snapshot_belongs_to_the_clicked_row_if_duplicate_ids_are_repaired() {
        let mut config = config_with_account(true);
        let first = config.accounts[0].clone();
        let mut second = first.clone();
        second.username = "second@example.test".into();
        config.accounts.push(second.clone());
        let mut app = account_test_app(config);
        super::open_account_editor(&egui::Context::default(), &mut app, second.clone());
        let original = app.account_editor_original.as_deref();
        let validate =
            |current: &[Account]| super::validate_save_snapshot(&second.id, original, current);
        assert_eq!(
            validate(&app.config.accounts),
            Err("This account cannot be identified uniquely")
        );
        assert_eq!(
            validate(std::slice::from_ref(&first)),
            Err("This account changed. Reopen the editor.")
        );
        assert_eq!(validate(std::slice::from_ref(&second)), Ok(()));
    }

    #[test]
    fn stale_editor_snapshot_cannot_overwrite_a_completed_enabled_toggle() {
        let mut authoritative = Account::new("old@example.com");
        authoritative.id = "account-1".to_string();
        authoritative.has_saved_password = true;
        authoritative.enabled = false;

        let mut stale_editor_snapshot = authoritative.clone();
        stale_editor_snapshot.username = "new@example.com".to_string();
        stale_editor_snapshot.remote_pc = "desktop.example.com".to_string();
        stale_editor_snapshot.vm_target = "Finance desktop".to_string();
        stale_editor_snapshot.vm_profile = "Work profile".to_string();
        stale_editor_snapshot.enabled = true;
        stale_editor_snapshot.iphone_authenticator_enabled = true;
        stale_editor_snapshot.move_mouse_in_vm = true;

        let rebased = rebase_editor_enabled_state(&stale_editor_snapshot, Some(&authoritative));

        assert_eq!(rebased.username, "new@example.com");
        assert!(!rebased.enabled);
        assert!(rebased.has_saved_password);
        #[cfg(target_os = "macos")]
        {
            assert_eq!(rebased.remote_pc, "desktop.example.com");
            assert_eq!(rebased.vm_target, "Finance desktop");
            assert_eq!(rebased.vm_profile, "Work profile");
            assert!(rebased.iphone_authenticator_enabled);
            assert!(rebased.move_mouse_in_vm);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn desktop_shortcut_must_be_unique_in_editor_and_authoritative_save() {
        let mut owner = Account::new("first@example.test");
        owner.vm_profile = "Work".into();
        owner.vm_target = "First desktop".into();
        owner.enabled = false;
        owner.desktop_shortcut = super::DesktopShortcut::new(super::DesktopShortcut::OPTION, '2');
        let config = AppConfig {
            accounts: vec![owner.clone()],
            ..Default::default()
        };
        assert!(super::validate_desktop_shortcut(&owner, &config.accounts).is_ok());
        let mut draft = Account::new("second@example.test");
        draft.desktop_shortcut = super::DesktopShortcut::new(super::DesktopShortcut::OPTION, '3');
        assert!(super::validate_desktop_shortcut(&draft, &config.accounts).is_ok());
        draft.desktop_shortcut = owner.desktop_shortcut;
        let ctx = egui::Context::default();
        let mut app = account_test_app(config.clone());
        let message = super::save_edited_account(&mut app, &ctx, &draft).unwrap_err();
        assert!(message.contains("first@example.test"));
        assert!(app.queued_account_transactions.is_empty());
        let result = super::execute_account_transaction(
            config,
            AccountTransactionIntent::Save {
                sequence: 1,
                account: draft,
                original: None,
                password: None,
            },
        );
        assert!(!result.applied);
        assert_eq!(result.status, Some(message));
        assert_eq!(result.config.accounts, [owner]);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_sign_in_edit_preserves_hidden_legacy_values_through_the_save_queue() {
        let ctx = egui::Context::default();
        let mut config = config_with_account(true);
        let saved = &mut config.accounts[0];
        saved.remote_pc = " https://legacy.example:3389 ".into();
        saved.vm_target = " Legacy desktop name ".into();
        saved.vm_profile = " Old profile ".into();
        saved.iphone_authenticator_enabled = true;
        let mut draft = saved.clone();
        draft.username = "updated@example.test".into();
        let mut app = account_test_app(config.clone());
        app.pending_account_transaction =
            Some(super::PendingAccountTransaction::inert_for_test(config));
        let saved = app.config.accounts[0].clone();
        super::open_account_editor(&ctx, &mut app, saved);
        super::save_edited_account(&mut app, &ctx, &draft).unwrap();
        let Some(AccountTransactionIntent::Save {
            account,
            original,
            password,
            ..
        }) = app.queued_account_transactions.pop_front()
        else {
            panic!("the edited sign-in should be queued for saving");
        };
        assert!(original.is_some());
        assert!(password.is_none());
        assert_eq!(account, draft);

        let authoritative = Account {
            remote_pc: "latest.example.test".into(),
            vm_target: "7527e219-c1c6-4983-8f45-da55db2fc376".into(),
            vm_profile: "New profile".into(),
            iphone_authenticator_enabled: false,
            enabled: false,
            ..app.config.accounts[0].clone()
        };
        let rebased = rebase_editor_enabled_state(&account, Some(&authoritative));
        assert_eq!(
            rebased,
            Account {
                username: draft.username,
                ..authoritative
            }
        );
    }

    #[test]
    fn successful_password_writes_drop_rollback_secrets_before_stale_cleanup() {
        let implementation = include_str!("accounts.rs");
        let save = implementation
            .split_once("fn save_edited_account(")
            .expect("save_edited_account must exist")
            .1
            .split_once("fn restore_and_verify_password(")
            .expect("save_edited_account boundary must exist")
            .0;

        assert_eq!(
            save.matches("finish_successful_password_write_after_secret_drop(")
                .count(),
            2,
            "both successful save paths must use the secret-drop boundary"
        );
    }

    #[test]
    fn account_password_transactions_bind_journal_and_payload_to_forward_revision() {
        let implementation = include_str!("accounts.rs");
        let save = implementation
            .split_once("fn save_edited_account(")
            .expect("save_edited_account must exist")
            .1
            .split_once("fn account_mutations_ready_or_stop(")
            .expect("save_edited_account boundary must exist")
            .0;

        assert_eq!(
            save.matches("begin_account_config_save_journal_with_revision(")
                .count(),
            2,
            "both password transaction paths need an authenticated forward journal marker"
        );
        assert_eq!(
            save.matches("write_account_password_owned_with_revision(")
                .count(),
            2,
            "new password writes must carry the same forward revision marker"
        );
        assert_eq!(
            save.matches("write_account_password_borrowed_with_revision(")
                .count(),
            1,
            "username rebinding must carry the forward revision marker"
        );
        assert!(!save.contains("write_account_password_owned("));
        assert!(!save.contains("write_account_password_borrowed("));
    }

    #[test]
    fn rollback_secret_drop_helper_runs_before_followup_work() {
        struct DropProbe<'a>(&'a RefCell<Vec<&'static str>>);
        impl Drop for DropProbe<'_> {
            fn drop(&mut self) {
                self.0.borrow_mut().push("drop-secret");
            }
        }

        let events = RefCell::new(Vec::new());
        drop_rollback_secret_before_followup(DropProbe(&events), || {
            events.borrow_mut().push("followup-io");
        });
        assert_eq!(events.into_inner(), vec!["drop-secret", "followup-io"]);
    }

    #[test]
    fn successful_write_helper_drops_secret_even_without_a_receipt() {
        struct DropProbe<'a>(&'a RefCell<Vec<&'static str>>);
        impl Drop for DropProbe<'_> {
            fn drop(&mut self) {
                self.0.borrow_mut().push("drop-secret");
            }
        }

        let events = RefCell::new(Vec::new());
        let outcome = finish_successful_password_write_after_secret_drop(
            DropProbe(&events),
            &"account-1".to_string(),
            None,
        );
        events.borrow_mut().push("after-helper");
        assert!(outcome.is_none());
        assert_eq!(events.into_inner(), vec!["drop-secret", "after-helper"]);
    }

    #[test]
    fn failed_password_write_is_rolled_back_and_read_back_before_confirmation() {
        let account = Account::new("user@example.com");
        let events = RefCell::new(Vec::new());

        let result = restore_and_verify_password_with(
            &account,
            "previous-secret",
            true,
            Some("11111111-1111-4111-8111-111111111111"),
            |saved_account, password, use_keyring, rollback_marker| {
                assert_eq!(saved_account.id, account.id);
                assert_eq!(password, "previous-secret");
                assert!(use_keyring);
                assert_eq!(
                    rollback_marker,
                    Some("11111111-1111-4111-8111-111111111111")
                );
                events.borrow_mut().push("restore");
                Err::<(), _>(anyhow::anyhow!("ambiguous backend result"))
            },
            |loaded_account, use_keyring| {
                assert_eq!(loaded_account.id, account.id);
                assert!(use_keyring);
                events.borrow_mut().push("verify");
                Ok((
                    zeroize::Zeroizing::new("previous-secret".to_string()),
                    Some("11111111-1111-4111-8111-111111111111".to_string()),
                ))
            },
        );

        assert!(matches!(
            result,
            PasswordRollbackWrite::VerifiedRecoveryPending
        ));
        assert_eq!(events.into_inner(), vec!["restore", "verify"]);
    }

    #[test]
    fn password_rollback_intent_is_durable_before_compensating_write() {
        let account = Account::new("user@example.com");
        let events = RefCell::new(Vec::new());

        let result = restore_and_verify_password_after_journal_with(
            &account,
            "previous-secret",
            true,
            Some("11111111-1111-4111-8111-111111111111".to_string()),
            |_, _, marker| {
                assert_eq!(marker, "11111111-1111-4111-8111-111111111111");
                events.borrow_mut().push("mark-rollback");
                Ok(())
            },
            |_, _, _, marker| {
                assert_eq!(marker, Some("11111111-1111-4111-8111-111111111111"));
                events.borrow_mut().push("restore-password");
                Ok(())
            },
            |_, _| {
                events.borrow_mut().push("verify-password");
                Ok((
                    zeroize::Zeroizing::new("previous-secret".to_string()),
                    Some("11111111-1111-4111-8111-111111111111".to_string()),
                ))
            },
        );

        assert!(matches!(result, PasswordRollbackWrite::Verified(())));
        assert_eq!(
            events.into_inner(),
            vec!["mark-rollback", "restore-password", "verify-password"]
        );
    }

    #[test]
    fn password_rollback_does_not_write_when_intent_transition_fails() {
        let account = Account::new("user@example.com");

        let result = restore_and_verify_password_after_journal_with(
            &account,
            "previous-secret",
            false,
            Some("11111111-1111-4111-8111-111111111111".to_string()),
            |_, _, _| anyhow::bail!("journal replacement failed"),
            |_, _, _, _| -> anyhow::Result<()> {
                panic!("password rollback must wait for durable intent")
            },
            |_, _| -> anyhow::Result<(zeroize::Zeroizing<String>, Option<String>)> {
                panic!("password verification must wait for durable intent")
            },
        );

        assert!(matches!(result, PasswordRollbackWrite::Unconfirmed));
    }

    #[test]
    fn committed_rollback_intent_warning_keeps_recovery_pending() {
        let account = Account::new("user@example.com");

        let result = restore_and_verify_password_after_journal_with(
            &account,
            "previous-secret",
            true,
            Some("11111111-1111-4111-8111-111111111111".to_string()),
            |_, _, _| Err(committed_config_write_test_error()),
            |_, _, _, _| Ok(()),
            |_, _| {
                Ok((
                    zeroize::Zeroizing::new("previous-secret".to_string()),
                    Some("11111111-1111-4111-8111-111111111111".to_string()),
                ))
            },
        );

        assert!(matches!(
            result,
            PasswordRollbackWrite::VerifiedRecoveryPending
        ));
    }

    #[test]
    fn password_rollback_is_not_confirmed_when_read_back_differs() {
        let account = Account::new("user@example.com");

        assert!(matches!(
            restore_and_verify_password_with(
                &account,
                "previous-secret",
                false,
                None,
                |_, _, _, _| Ok(()),
                |_, _| {
                    Ok((
                        zeroize::Zeroizing::new("unexpected-secret".to_string()),
                        None,
                    ))
                },
            ),
            PasswordRollbackWrite::Unconfirmed
        ));
    }

    #[test]
    fn password_rollback_is_not_confirmed_without_matching_marker() {
        let account = Account::new("user@example.com");

        assert!(matches!(
            restore_and_verify_password_with(
                &account,
                "previous-secret",
                false,
                Some("11111111-1111-4111-8111-111111111111"),
                |_, _, _, _| Ok(()),
                |_, _| {
                    Ok((
                        zeroize::Zeroizing::new("previous-secret".to_string()),
                        Some("22222222-2222-4222-8222-222222222222".to_string()),
                    ))
                },
            ),
            PasswordRollbackWrite::Unconfirmed
        ));
    }

    #[test]
    fn enabled_account_conflict_policy_matches_email_only() {
        let mut existing = Account::new(" User@Example.com ");
        existing.enabled = true;

        assert!(enabled_account_conflicts_with_candidate(
            &existing,
            "user@example.com"
        ));
        assert!(!enabled_account_conflicts_with_candidate(
            &existing,
            "other@example.com"
        ));

        existing.enabled = false;
        assert!(!enabled_account_conflicts_with_candidate(
            &existing,
            "user@example.com"
        ));
    }

    #[test]
    fn password_editor_copy_text_is_suppressed_only_when_focused() {
        for (focused, expected_copy_text) in
            [(true, None), (false, Some("diagnostic text".to_string()))]
        {
            let ctx = egui::Context::default();
            ctx.copy_text("diagnostic text".to_string());

            suppress_password_clipboard_output(&ctx, focused);

            assert_eq!(
                ctx.output(|output| {
                    output.commands.iter().find_map(|command| match command {
                        egui::OutputCommand::CopyText(text) => Some(text.clone()),
                        _ => None,
                    })
                }),
                expected_copy_text
            );
        }
    }

    #[test]
    fn password_editor_scrubs_cloned_raw_secret_events_but_retains_normal_input() {
        let normal_key = egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: Some(egui::Key::Tab),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let mut events = vec![
            egui::Event::Text("typed-secret".to_string()),
            egui::Event::Paste("pasted-secret".to_string()),
            egui::Event::Ime(egui::ImeEvent::Preedit("composed-secret".to_string())),
            egui::Event::Ime(egui::ImeEvent::Commit("committed-secret".to_string())),
            egui::Event::Copy,
            egui::Event::Cut,
            egui::Event::Ime(egui::ImeEvent::Enabled),
            normal_key.clone(),
        ];

        scrub_password_event_copies(&mut events);

        assert_eq!(
            events,
            vec![egui::Event::Ime(egui::ImeEvent::Enabled), normal_key]
        );
    }

    #[test]
    fn password_editor_uses_fixed_allocation_and_wipes_deleted_utf8_bytes() {
        let mut password = empty_password_buffer();
        let original_ptr = password.as_ptr();
        append_password_input(&mut password, "secret💣");
        assert_eq!(password.as_ptr(), original_ptr);
        let old_len = password.len();

        pop_password_char(&mut password);

        assert_eq!(password.as_str(), "secret");
        let removed_len = old_len - password.len();
        let removed = unsafe {
            std::slice::from_raw_parts(password.as_ptr().add(password.len()), removed_len)
        };
        assert!(removed.iter().all(|byte| *byte == 0));
    }

    #[test]
    fn password_editor_display_masks_and_reveals_unicode_without_changing_password() {
        let password = zeroize::Zeroizing::new("sëcret🔐".to_string());
        let original_ptr = password.as_ptr();

        let masked = password_editor_display(password.as_str(), false, "Password");
        let expected_mask: String = std::iter::repeat_n(
            egui::epaint::text::PASSWORD_REPLACEMENT_CHAR,
            password.chars().count(),
        )
        .collect();
        assert_eq!(masked, expected_mask);
        assert!(!masked.contains(password.as_str()));

        let revealed = password_editor_display(password.as_str(), true, "Password");
        assert_eq!(revealed, password.as_str());
        assert_eq!(revealed.as_ptr(), original_ptr);
        assert_eq!(password.as_str(), "sëcret🔐");
    }

    #[test]
    fn empty_password_uses_hint_in_both_visibility_modes() {
        for reveal in [false, true] {
            let display = password_editor_display("", reveal, "Password");
            assert_eq!(display, "Password");
        }
    }

    #[test]
    fn password_editor_regions_embed_visibility_in_single_control() {
        let outer = egui::Rect::from_min_size(
            egui::pos2(17.0, 23.0),
            egui::vec2(ACCOUNT_EDITOR_FIELD_WIDTH, ACCOUNT_EDITOR_CONTROL_HEIGHT),
        );
        let (text, visibility) = password_editor_regions(outer);

        assert_eq!(outer.size(), egui::vec2(332.0, 28.0));
        assert_eq!(visibility.size(), egui::vec2(38.0, 28.0));
        assert_eq!(visibility.width(), ACCOUNT_EDITOR_TOGGLE_WIDTH);
        assert!(outer.contains_rect(visibility));
        assert_eq!(text.union(visibility), outer);
        assert_eq!(text.right(), visibility.left());
        assert_eq!(visibility.right(), outer.right());
        assert_eq!(text.center().y, visibility.center().y);
    }

    #[test]
    fn account_editor_shows_validation_and_keeps_the_draft_in_view() {
        let ctx = egui::Context::default();
        #[cfg(target_os = "macos")]
        ctx.enable_accesskit();
        crate::ui::theme::apply(&ctx);
        let mut app = account_test_app(AppConfig::default());
        let original_status = app.status_message.clone();
        let mut draft = Account::new(if cfg!(target_os = "macos") {
            "user@example.test"
        } else {
            ""
        });
        draft.remote_pc = "https://invalid.example".into();
        let escape = || {
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]
        };
        #[cfg(target_os = "macos")]
        {
            draft.vm_target = "Selected desktop".into();
            draft.vm_device_id = "workspace:selected".into();
            draft.reconnect_locked_vm = false;
        }
        app.temp_password.push_str("fixture");
        let mut height = if cfg!(target_os = "macos") {
            428.0
        } else {
            173.0
        };
        let panel_frame = crate::ui::theme::tab_content_frame();
        let margin = panel_frame.total_margin();
        #[cfg(target_os = "macos")]
        let picker_id = egui::Id::new(("windows_app_devices", &draft.id));
        #[cfg(target_os = "macos")]
        {
            let task = super::DeviceTask(Arc::new(std::sync::OnceLock::from(Ok(
                super::DeviceChoices {
                    saved: vec![super::DeviceChoice {
                        id: "workspace:fixture".into(),
                        name: "Desktop".into(),
                        owner: "Work".into(),
                        remote_pc: None,
                        ambiguous: false,
                    }],
                    ..Default::default()
                },
            ))));
            ctx.data_mut(|data| data.insert_temp(picker_id, task));
        }
        let mut render = |app: &mut AutoLoginApp, events| {
            let mut close = false;
            let size = egui::vec2(super::ACCOUNT_EDITOR_WIDTH, height);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            };
            let frame = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default()
                    .frame(panel_frame)
                    .show_inside(ui, |ui| {
                        let body = egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                close = super::account_editor_contents(ui, app, &mut draft, false);
                            });
                        if !close && !ui.ctx().will_discard() {
                            height = (body.content_size.y + margin.sum().y).ceil();
                        }
                    });
            });
            (frame, close, size)
        };
        render(&mut app, vec![]);
        let (frame, _, size) = render(&mut app, vec![]);
        let save = visible_text_rects(&frame, "Save")[0];
        let panel_right = size.x - margin.right;
        let white_cards = frame
            .shapes
            .iter()
            .filter_map(|item| match &item.shape {
                egui::Shape::Rect(rect)
                    if rect.fill == egui::Color32::WHITE
                        && rect.corner_radius == egui::CornerRadius::same(10) =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            white_cards.len(),
            if cfg!(target_os = "macos") { 3 } else { 1 }
        );
        for name in ["SIGN-IN", "Email", "Password"] {
            assert!(!visible_text_rects(&frame, name).is_empty(), "{name}");
        }
        for name in [
            "CONNECTION",
            "Remote PC",
            "Open desktop",
            "Record Shortcut",
            "VM device",
            "Selected desktop",
            "2FA",
            "Use iPhone",
            "Move mouse in VM",
        ] {
            assert_eq!(
                !visible_text_rects(&frame, name).is_empty(),
                cfg!(target_os = "macos"),
                "{name}"
            );
        }
        assert!(visible_text_rects(&frame, "Import").is_empty());
        let field_for = |text| {
            let text = visible_text_rects(&frame, text)[0];
            frame
                .shapes
                .iter()
                .find_map(|item| match &item.shape {
                    egui::Shape::Rect(rect)
                        if rect.rect.contains(text.center())
                            && (rect.rect.height() - ACCOUNT_EDITOR_CONTROL_HEIGHT).abs() < 1.0 =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .unwrap()
        };
        let heading = frame
            .shapes
            .iter()
            .find_map(|item| match &item.shape {
                egui::Shape::Text(text) if text.galley.text() == "SIGN-IN" => Some(text.pos),
                _ => None,
            })
            .unwrap();
        let sign_in = white_cards[0].shrink(crate::ui::theme::compact_frame().stroke.width);
        let email = field_for(if cfg!(target_os = "macos") {
            "user@example.test"
        } else {
            "user@domain.com"
        });
        let password = field_for("•••••••");
        let row_gap = password.top() - email.bottom();
        assert_eq!(row_gap, 8.0);
        assert_eq!(email.x_range(), password.x_range());
        assert_eq!(sign_in.right() - password.right(), row_gap);
        assert_eq!(sign_in.bottom() - password.bottom(), row_gap);
        for inset in [heading.x - sign_in.left(), heading.y - sign_in.top()] {
            assert!((inset - row_gap).abs() <= 1.0, "heading inset {inset}");
        }
        for cards in white_cards.windows(2) {
            assert_eq!(cards[1].top() - cards[0].bottom(), row_gap);
        }
        #[cfg(target_os = "macos")]
        {
            let vm = field_for("Selected desktop");
            let remote_pc = field_for("https://invalid.example");
            let shortcut = field_for("Record Shortcut");
            let info_for = |label: &str| {
                let tree = frame.platform_output.accesskit_update.as_ref().unwrap();
                let bounds = tree
                    .nodes
                    .iter()
                    .find_map(|(_, node)| {
                        (node.role() == egui::accesskit::Role::Button
                            && node.label() == Some(label))
                        .then(|| node.bounds().unwrap())
                    })
                    .unwrap_or_else(|| panic!("missing information button {label}"));
                egui::Rect::from_min_max(
                    egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
                    egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
                )
            };
            let vm_info = info_for("About VM device");
            let reconnect_info = info_for("About Reconnect when locked");
            let mouse_info = info_for("About Move mouse in VM");
            let iphone_info = info_for("About Use iPhone");
            assert_eq!(
                vm_info.size(),
                egui::vec2(24.0, ACCOUNT_EDITOR_CONTROL_HEIGHT)
            );
            for (caption, info) in [
                ("VM device", vm_info),
                ("Reconnect when locked", reconnect_info),
                ("Move mouse in VM", mouse_info),
                ("Use iPhone", iphone_info),
            ] {
                assert_eq!(info.size(), vm_info.size());
                let text = visible_text_rects(&frame, caption)[0];
                let gap = info.left() - text.right();
                assert!((gap - 4.0).abs() <= 1.0, "{caption} gap is {gap}");
                assert!((info.center().y - text.center().y).abs() <= 2.0);
                let (hovered, _, _) =
                    render(&mut app, vec![egui::Event::PointerMoved(info.center())]);
                assert_eq!(
                    hovered.platform_output.cursor_icon,
                    egui::CursorIcon::PointingHand,
                    "{caption}"
                );
                let highlight = hovered
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Rect(rect) if rect.rect == info => Some(rect),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("missing hover on {caption} info button"));
                assert_eq!(highlight.fill, crate::ui::theme::SURFACE, "{caption}");
                assert_eq!(
                    highlight.stroke,
                    egui::Stroke::new(1.0, crate::ui::theme::STROKE),
                    "{caption}"
                );
            }
            assert_eq!(remote_pc.x_range(), email.x_range());
            assert_eq!(remote_pc.top() - vm.bottom(), row_gap);
            assert_eq!(vm.x_range(), email.x_range());
            assert!(vm_info.right() < vm.left());
            assert_eq!(vm.height(), remote_pc.height());
            assert!(
                visible_text_rects(&frame, "Matches the active session to this account.")
                    .is_empty()
            );
            let reconnect = visible_text_rects(&frame, "Reconnect when locked")[0];
            assert!(remote_pc.bottom() < reconnect.top());
            let reconnect_bottom = if crate::macos_lock_screen::supported() {
                reconnect.bottom()
            } else {
                let warning =
                    visible_text_rects(&frame, "Automatic reconnect requires macOS 14 or later.")
                        [0];
                assert!(reconnect.bottom() < warning.top());
                warning.bottom()
            };
            assert!(frame.shapes.iter().any(|item| matches!(
                &item.shape, egui::Shape::LineSegment { points: [left, right], .. }
                    if left.y == right.y && reconnect_bottom < left.y && left.y < shortcut.top()
                        && left.x < remote_pc.left() && right.x == remote_pc.right()
            )));
            assert_eq!(shortcut.x_range(), remote_pc.x_range());

            let vm_help = "Enter and your shortcut open this desktop.";
            assert!(visible_text_rects(&frame, vm_help).is_empty());
            for (saved_accounts, dismiss, guidance) in [
                (
                    vec![],
                    escape(),
                    "With one account, the address is optional.",
                ),
                (
                    vec![Account::new("other@example.test")],
                    click(heading),
                    "With multiple accounts, the address identifies the locked desktop.",
                ),
            ] {
                app.config.accounts = saved_accounts;
                assert!(!render(&mut app, click(vm_info.center())).1);
                let (opened, _, _) = render(&mut app, vec![]);
                let summary = visible_text_rects(&opened, vm_help)[0];
                let address = visible_text_rects(
                    &opened,
                    "Choosing a desktop imports its address from Windows App.",
                )[0];
                let reconnect = visible_text_rects(&opened, "Reconnect")[0];
                let note = visible_text_rects(&opened, guidance)[0];
                assert!(
                    summary.bottom() < address.top() && address.bottom() + 6.0 <= reconnect.top()
                );
                assert!(reconnect.bottom() < note.top());
                for text in [address, reconnect, note] {
                    assert!((text.left() - summary.left()).abs() <= 1.0);
                }
                let mut outside_click = click(heading);
                let release = outside_click.pop().unwrap();
                let (pressed, _, _) = render(&mut app, outside_click);
                assert_eq!(visible_text_rects(&pressed, vm_help).len(), 1);
                render(
                    &mut app,
                    vec![egui::Event::PointerMoved(heading + egui::vec2(12.0, 0.0))],
                );
                render(&mut app, vec![egui::Event::PointerMoved(heading), release]);
                let (after_drag, _, _) = render(&mut app, vec![]);
                assert_eq!(visible_text_rects(&after_drag, vm_help).len(), 1);
                assert!(!egui::Popup::is_id_open(&ctx, picker_id.with("menu")));
                assert_eq!(ctx.data(|d| d.count::<super::RemotePcLookup>()), 1);
                assert!(!render(&mut app, dismiss).1);
                let (closed, _, _) = render(&mut app, vec![]);
                assert!(visible_text_rects(&closed, vm_help).is_empty());
                assert!(visible_text_rects(&closed, guidance).is_empty());
            }

            assert!(visible_text_rects(&frame, super::VM_MOUSE_HELP).is_empty());
            let edge = mouse_info.right_center();
            assert!(!render(&mut app, click(edge + egui::vec2(6.0, 0.0))).1);
            let (outside, _, _) = render(&mut app, vec![]);
            assert!(visible_text_rects(&outside, super::VM_MOUSE_HELP).is_empty());
            assert!(!render(&mut app, click(edge + egui::vec2(5.0, 0.0))).1);
            let (opened, _, _) = render(&mut app, vec![]);
            assert_eq!(visible_text_rects(&opened, super::VM_MOUSE_HELP).len(), 1);
            assert_eq!(visible_text_rects(&opened, "Which window").len(), 1);
            // The same click on the anchor toggles the open popup closed.
            assert!(!render(&mut app, click(edge + egui::vec2(5.0, 0.0))).1);
            let (closed, _, _) = render(&mut app, vec![]);
            assert!(visible_text_rects(&closed, super::VM_MOUSE_HELP).is_empty());

            let switch_node = |output: &egui::FullOutput| {
                let tree = output.platform_output.accesskit_update.as_ref().unwrap();
                let (_, node) = tree
                    .nodes
                    .iter()
                    .find(|(_, node)| {
                        node.role() == egui::accesskit::Role::CheckBox
                            && node.label() == Some("Use iPhone")
                    })
                    .expect("account 2FA switch");
                (node.bounds().unwrap(), node.toggled().unwrap())
            };
            let (bounds, state) = switch_node(&frame);
            assert_eq!(state, egui::accesskit::Toggled::False);
            let pos = egui::pos2(
                (bounds.x0 + bounds.x1) as f32 * 0.5,
                (bounds.y0 + bounds.y1) as f32 * 0.5,
            );
            let label = visible_text_rects(&frame, "Use iPhone")[0];
            assert!(label.right() < bounds.x0 as f32);
            assert!((label.center().y - pos.y).abs() < 2.0);
            let track = frame
                .shapes
                .iter()
                .find_map(|item| match &item.shape {
                    egui::Shape::Rect(r)
                        if r.rect.contains(pos)
                            && r.rect.size() == crate::ui::toggle::SWITCH_TRACK_SIZE =>
                    {
                        Some(r.rect)
                    }
                    _ => None,
                })
                .expect("2FA switch track");
            assert_eq!(track.right(), remote_pc.right());
            assert!(iphone_info.right() < bounds.x0 as f32);
            assert!(visible_text_rects(&frame, super::ACCOUNT_2FA_HELP).is_empty());
            assert!(!render(&mut app, click(iphone_info.center())).1);
            let (opened, _, _) = render(&mut app, vec![]);
            assert_eq!(
                visible_text_rects(&opened, "Choose your iPhone in Settings → 2FA → Devices.")
                    .len(),
                1
            );
            assert_eq!(
                visible_text_rects(&opened, super::ACCOUNT_2FA_HELP).len(),
                1
            );
            assert_eq!(visible_text_rects(&opened, "On your iPhone").len(), 1);
            assert_eq!(visible_text_rects(&opened, "Device").len(), 1);
            assert_eq!(switch_node(&opened).1, egui::accesskit::Toggled::False);
            assert!(!render(&mut app, escape()).1);
            let (closed, _, _) = render(&mut app, vec![]);
            assert!(visible_text_rects(&closed, super::ACCOUNT_2FA_HELP).is_empty());
            for expected in [
                egui::accesskit::Toggled::True,
                egui::accesskit::Toggled::False,
            ] {
                let (changed, close, _) = render(&mut app, click(pos));
                assert!(!close);
                assert_eq!(switch_node(&changed).1, expected);
            }
        }
        assert!(visible_text_rects(&frame, "Sign-in details…").is_empty());
        assert!(visible_text_rects(&frame, "Microsoft Authenticator").is_empty());
        assert!(visible_text_rects(&frame, "Desktop ID").is_empty());
        assert!(visible_text_rects(&frame, "With a linked VM, AutoLogin can:").is_empty());
        assert!(visible_text_rects(&frame, "•").is_empty());
        for card in white_cards {
            assert!(
                (card.left() - margin.left).abs() < 0.6 && (card.right() - panel_right).abs() < 0.6,
                "card {card:?}, panel right {panel_right}"
            );
        }
        let save_button = frame
            .shapes
            .iter()
            .find_map(|item| match &item.shape {
                egui::Shape::Rect(rect)
                    if rect.fill == crate::ui::theme::ACCENT
                        && rect.rect.contains(save.center()) =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .unwrap();
        assert!((save_button.right() - panel_right).abs() < 0.6);
        assert_eq!(save_button.size(), egui::vec2(82.0, 30.0));
        assert!((size.y - save_button.bottom() - margin.bottom).abs() <= 1.0);
        assert!(visible_text_rects(&frame, "Cancel")[0].right() < save.left());
        let (_, close, _) = render(&mut app, click(save.center()));
        assert!(!close);
        render(&mut app, vec![]); // Measure the validation message before the viewport resizes.
        let (frame, _, size) = render(&mut app, vec![]);
        let message = if cfg!(target_os = "macos") {
            "Read a valid Remote PC address from Windows App or clear the device selection."
        } else {
            "Email is required"
        };
        assert_eq!(visible_text_rects(&frame, message).len(), 1);
        let save = visible_text_rects(&frame, "Save")[0];
        assert!(save.right() < size.x && save.bottom() < size.y);
        #[cfg(target_os = "macos")]
        {
            let choose = visible_text_rects(&frame, "Selected desktop")[0];
            render(&mut app, click(choose.center()));
            let (menu, _, _) = render(&mut app, vec![]);
            assert_eq!(visible_text_rects(&menu, "Desktop").len(), 1);
            assert!(!render(&mut app, escape()).1);
            render(&mut app, vec![]);
        }
        for (modifiers, closes) in [
            (egui::Modifiers::NONE, true),
            (egui::Modifiers::SHIFT, true),
            (egui::Modifiers::ALT, true),
            (egui::Modifiers::SHIFT | egui::Modifiers::ALT, true),
            (egui::Modifiers::MAC_CMD | egui::Modifiers::COMMAND, false),
            (egui::Modifiers::CTRL, false),
        ] {
            let mut events = escape();
            if let egui::Event::Key {
                modifiers: input, ..
            } = &mut events[0]
            {
                *input = modifiers;
            }
            assert_eq!(render(&mut app, events).1, closes, "{modifiers:?}");
        }
        assert_eq!(draft.remote_pc, "https://invalid.example");
        assert_eq!(app.temp_password.as_str(), "fixture");
        assert_eq!(app.status_message, original_status);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn account_editor_keeps_shortcut_available_but_requires_vm_for_mouse_movement() {
        for is_existing in [false, true] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            crate::ui::theme::apply(&ctx);
            let mut draft = Account::new("user@example.test");
            draft.reconnect_locked_vm = false;
            let shortcut =
                super::DesktopShortcut::new(super::DesktopShortcut::CONTROL, '7').unwrap();
            let chord_label = shortcut.to_string();
            let mut config = AppConfig::default();
            if is_existing {
                draft.has_saved_password = true;
                draft.desktop_shortcut = Some(shortcut);
                config.accounts.push(draft.clone());
            }
            let mut app = account_test_app(config.clone());
            app.pending_account_toggle = Some(PendingAccountToggle::inert_for_test(config));
            let picker_id = egui::Id::new(("windows_app_devices", &draft.id));
            let choices = super::DeviceChoices {
                saved: vec![super::DeviceChoice {
                    id: "workspace:test".into(),
                    name: "Test desktop".into(),
                    owner: "Work".into(),
                    remote_pc: None,
                    ambiguous: false,
                }],
                ..Default::default()
            };
            let task = super::DeviceTask(Arc::new(std::sync::OnceLock::from(Ok(choices))));
            ctx.data_mut(|data| data.insert_temp(picker_id, task));
            let mut render = |draft: &mut Account, events| {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(super::ACCOUNT_EDITOR_WIDTH, 700.0),
                    )),
                    events,
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| {
                    super::account_editor_contents(ui, &mut app, draft, is_existing);
                })
            };
            let assert_recorder = |frame: &egui::FullOutput, title: &str| {
                let caption = visible_text_rects(frame, "Open desktop")[0];
                assert_eq!(visible_text_rects(frame, title).len(), 1);
                let tree = frame.platform_output.accesskit_update.as_ref().unwrap();
                let node = tree
                    .nodes
                    .iter()
                    .map(|(_, node)| node)
                    .find(|node| {
                        node.role() == egui::accesskit::Role::Button && node.label() == Some(title)
                    })
                    .expect("accessible shortcut button");
                assert!(!node.is_disabled());
                assert!(tree.nodes.iter().any(|(id, caption)| {
                    node.labelled_by().contains(id) && caption.value() == Some("Open desktop")
                }));
                let connection = visible_text_rects(frame, "CONNECTION")[0];
                assert!(frame.shapes.iter().any(|item| matches!(
                    &item.shape, egui::Shape::LineSegment { points: [a, b], .. }
                        if a.y == b.y && b.x - a.x > 300.0 && connection.bottom() < a.y && a.y < caption.top()
                )));
            };
            let assert_mouse_switch = |frame: &egui::FullOutput, disabled: bool| {
                let mouse_switch = frame
                    .platform_output
                    .accesskit_update
                    .as_ref()
                    .unwrap()
                    .nodes
                    .iter()
                    .map(|(_, node)| node)
                    .find(|node| {
                        node.role() == egui::accesskit::Role::CheckBox
                            && node.label() == Some("Move mouse in VM")
                    })
                    .expect("mouse switch is visible");
                assert_eq!(mouse_switch.is_disabled(), disabled);
                let bounds = mouse_switch.bounds().unwrap();
                egui::pos2(
                    ((bounds.x0 + bounds.x1) / 2.0) as f32,
                    ((bounds.y0 + bounds.y1) / 2.0) as f32,
                )
            };
            render(&mut draft, vec![]);
            let frame = render(&mut draft, vec![]);
            assert!(visible_text_rects(&frame, "Move mouse in VM").is_empty());
            assert!(frame
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .all(|(_, node)| node.label() != Some("Move mouse in VM")
                    && node.label() != Some("About Move mouse in VM")));
            assert!(!draft.move_mouse_in_vm, "a VM must be selected first");
            assert!(!draft.vm_mouse_movement_enabled());
            if is_existing {
                assert_recorder(&frame, &chord_label);
                assert_eq!(draft.desktop_shortcut, Some(shortcut));
            } else {
                assert_recorder(&frame, "Record Shortcut");
                draft.desktop_shortcut = Some(shortcut);
                assert_recorder(&render(&mut draft, vec![]), &chord_label);
            }
            assert!(draft.remote_pc.is_empty());
            assert!(visible_text_rects(&frame, "Read from open VM…").is_empty());
            let picker = visible_text_rects(&frame, "Choose device…")[0];
            render(&mut draft, click(picker.center()));
            let menu = render(&mut draft, vec![]);
            let device = visible_text_rects(&menu, "Test desktop")[0];
            render(&mut draft, click(device.center()));
            let linked = render(&mut draft, vec![]);
            assert!(draft.remote_pc.is_empty());
            assert_recorder(&linked, &chord_label);
            assert!(visible_text_rects(&linked, "Read from open VM…").is_empty());
            assert_eq!(ctx.data(|d| d.count::<super::RemotePcLookup>()), 1);
            let mouse_switch = assert_mouse_switch(&linked, false);
            let switch_id = linked
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some("Move mouse in VM"))
                .unwrap()
                .0;
            let mouse_label = visible_text_rects(&linked, "Move mouse in VM")[0];
            render(&mut draft, click(mouse_label.center()));
            assert!(
                !draft.move_mouse_in_vm,
                "the label must not toggle the switch"
            );
            render(&mut draft, click(mouse_switch));
            assert!(draft.move_mouse_in_vm);
            assert!(draft.vm_mouse_movement_enabled());
            draft.remote_pc = "desktop.example.test".into();
            let addressed = render(&mut draft, vec![]);
            assert!(visible_text_rects(&addressed, "Read from open VM…").is_empty());

            render(&mut draft, click(picker.center()));
            let menu = render(&mut draft, vec![]);
            let clear = visible_text_rects(&menu, "Clear selection")[0];
            render(&mut draft, click(clear.center()));
            let unlinked = render(&mut draft, vec![]);
            assert_recorder(&unlinked, &chord_label);
            assert!(visible_text_rects(&unlinked, "Move mouse in VM").is_empty());
            render(
                &mut draft,
                vec![egui::Event::AccessKitActionRequest(
                    egui::accesskit::ActionRequest {
                        action: egui::accesskit::Action::Click,
                        target_tree: egui::accesskit::TreeId::ROOT,
                        target_node: switch_id,
                        data: None,
                    },
                )],
            );
            assert_eq!(draft.desktop_shortcut, Some(shortcut));
            assert!(draft.vm_target.is_empty());
            assert!(draft.move_mouse_in_vm);
            assert!(!draft.vm_mouse_movement_enabled());
            if is_existing {
                let saved = app.config.accounts[0].clone();
                super::open_account_editor(&ctx, &mut app, saved);
                super::save_edited_account(&mut app, &ctx, &draft).unwrap();
                let Some(AccountTransactionIntent::Save { account, .. }) =
                    app.queued_account_transactions.front()
                else {
                    panic!("saving an unlinked account must queue its shortcut");
                };
                assert_eq!(account.desktop_shortcut, Some(shortcut));
                assert!(account.move_mouse_in_vm);
                assert!(!account.vm_mouse_movement_enabled());
                assert!(account.vm_target.is_empty());
                assert!(account.remote_pc.is_empty());
            }
        }
    }

    #[test]
    fn account_editor_fields_keep_idle_outline_on_hover_and_focus_outline_distinct() {
        let ctx = egui::Context::default();
        crate::ui::theme::apply(&ctx);
        let mut strokes = None;

        let _ = ctx.run_ui(Default::default(), |ui| {
            let outer_hovered = ui.visuals().widgets.hovered.bg_stroke;
            account_editor_input_scope(ui, |ui| {
                strokes = Some((
                    ui.visuals().widgets.inactive.bg_stroke,
                    ui.visuals().widgets.hovered.bg_stroke,
                    ui.visuals().selection.stroke,
                    outer_hovered,
                ));
            });
            assert_eq!(ui.visuals().widgets.hovered.bg_stroke, outer_hovered);
        });

        let (idle, hovered, focused, outer_hovered) = strokes.unwrap();
        assert_eq!(hovered, idle);
        assert_ne!(focused, idle);
        assert_ne!(outer_hovered, idle);
    }

    #[test]
    fn embedded_visibility_button_does_not_advance_layout_cursor() {
        let ctx = egui::Context::default();
        crate::ui::theme::apply(&ctx);
        let mut result = None;

        let _ = ctx.run_ui(Default::default(), |ui| {
            let outer = egui::Rect::from_min_size(
                ui.cursor().min,
                egui::vec2(ACCOUNT_EDITOR_FIELD_WIDTH, ACCOUNT_EDITOR_CONTROL_HEIGHT),
            );
            let (_, visibility) = password_editor_regions(outer);
            let cursor_before = ui.cursor();
            let response = password_visibility_button(
                ui,
                visibility,
                password_editor_id("layout-test"),
                false,
            );
            result = Some((outer, visibility, cursor_before, ui.cursor(), response.rect));
        });

        let (outer, visibility, cursor_before, cursor_after, response_rect) = result.unwrap();
        assert_eq!(cursor_before, cursor_after);
        assert_eq!(response_rect, visibility);
        assert!(outer.contains_rect(response_rect));
    }

    #[test]
    fn revealed_password_is_masked_when_the_editor_window_loses_focus() {
        let ctx = egui::Context::default();
        crate::ui::theme::apply(&ctx);
        let mut app = account_test_app(AppConfig::default());
        let mut draft = Account::new("user@example.test");
        app.temp_password.push_str("fixture");
        let mut render = |app: &mut AutoLoginApp, focused, events| {
            ctx.run_ui(
                egui::RawInput {
                    focused,
                    events,
                    ..Default::default()
                },
                |ui| {
                    super::account_editor_contents(ui, app, &mut draft, false);
                },
            )
        };
        for (focused, events) in [
            (false, vec![egui::Event::WindowFocused(false)]),
            (
                true,
                vec![
                    egui::Event::WindowFocused(false),
                    egui::Event::WindowFocused(true),
                ],
            ),
        ] {
            app.show_password = true;
            let visible = render(&mut app, true, vec![]);
            assert!(!visible_text_rects(&visible, "fixture").is_empty());
            for frame in [
                render(&mut app, focused, events),
                render(&mut app, true, vec![]),
            ] {
                assert!(visible_text_rects(&frame, "fixture").is_empty());
                assert!(!visible_text_rects(&frame, "•••••••").is_empty());
            }
            assert!(!app.show_password);
            assert_eq!(app.temp_password.as_str(), "fixture");
        }
    }

    #[test]
    fn account_editor_centers_placeholders_and_values_in_their_fields() {
        let ctx = egui::Context::default();
        #[cfg(target_os = "macos")]
        ctx.enable_accesskit();
        crate::ui::theme::apply(&ctx);
        let mut app = account_test_app(AppConfig::default());
        let render = |draft: &mut Account, app: &mut AutoLoginApp, is_existing| {
            ctx.run_ui(Default::default(), |ui| {
                ui.set_width(
                    super::ACCOUNT_EDITOR_WIDTH
                        - crate::ui::theme::tab_content_frame().total_margin().sum().x,
                );
                super::account_editor_contents(ui, app, draft, is_existing);
            })
        };
        for (is_existing, password, reveal, expected_password) in [
            (false, "", false, "Password"),
            (true, "", false, "Leave blank to keep saved password"),
            (true, "sample", false, "••••••"),
            (true, "sample", true, "sample"),
        ] {
            let (email, host, expected_email, expected_host) = if is_existing {
                (
                    "me@example.test",
                    "vm.example",
                    "me@example.test",
                    "vm.example",
                )
            } else {
                ("", "", "user@domain.com", "No address")
            };
            let mut draft = Account::new(email);
            draft.remote_pc = host.into();
            app.temp_password = empty_password_buffer();
            app.temp_password.push_str(password);
            app.show_password = reveal;
            render(&mut draft, &mut app, is_existing);
            let frame = render(&mut draft, &mut app, is_existing);
            let text_rect = |value| {
                frame
                    .shapes
                    .iter()
                    .filter_map(|item| match &item.shape {
                        egui::Shape::Text(text) if text.galley.text() == value => {
                            Some(text.galley.rect.translate(text.pos.to_vec2()))
                        }
                        _ => None,
                    })
                    // The empty Add Account field and its caption both say “Password”.
                    .max_by(|a, b| a.left().total_cmp(&b.left()))
                    .unwrap_or_else(|| panic!("missing field text {value:?}"))
            };
            let enclosing_input = |text: egui::Rect| {
                frame.shapes.iter().find_map(|item| match &item.shape {
                    egui::Shape::Rect(field)
                        if field.rect.height() == ACCOUNT_EDITOR_CONTROL_HEIGHT
                            && !field.stroke.is_empty()
                            && field.rect.contains(text.center()) =>
                    {
                        Some(field.rect)
                    }
                    _ => None,
                })
            };
            let email = text_rect(expected_email);
            let field = enclosing_input(email).expect("email shows an input outline");
            assert!((email.center().y - field.center().y).abs() <= 1.0);
            assert!(email.left() - field.left() >= 8.0);
            let password = text_rect(expected_password);
            let password_field =
                enclosing_input(password).expect("password shows an input outline");
            assert!(
                (password.left() - email.left()).abs() <= 0.5,
                "password content must align with the email content"
            );
            assert!((password.center().y - password_field.center().y).abs() <= 1.0);
            #[cfg(target_os = "macos")]
            {
                let vm = text_rect("Choose device…");
                let host = text_rect(expected_host);
                assert!(
                    (email.left() - vm.left()).abs() <= 1.0,
                    "email {email:?}, vm {vm:?}"
                );
                assert!((host.left() - vm.left()).abs() <= 1.0);
                assert!((host.center().y - text_rect("Remote PC").center().y).abs() <= 1.0);
                assert!(
                    enclosing_input(host).is_none(),
                    "the imported address should appear as a read-only value"
                );
                let tree = frame.platform_output.accesskit_update.as_ref().unwrap();
                assert!(tree.nodes.iter().any(|(_, node)| {
                    node.role() == egui::accesskit::Role::Label
                        && node.value() == Some(expected_host)
                }));
                assert_eq!(visible_text_rects(&frame, "VM device").len(), 1);
            }
            #[cfg(not(target_os = "macos"))]
            assert!(visible_text_rects(&frame, expected_host).is_empty());
        }
    }

    #[test]
    fn account_editor_labels_are_left_aligned_and_controls_share_vertical_centers() {
        fn find_text_origin(shape: &egui::Shape, needle: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(text) if text.galley.text() == needle => Some(text.pos),
                egui::Shape::Vec(shapes) => shapes
                    .iter()
                    .find_map(|shape| find_text_origin(shape, needle)),
                _ => None,
            }
        }

        let ctx = egui::Context::default();
        crate::ui::theme::apply(&ctx);
        let mut username = String::new();
        let mut password = empty_password_buffer();
        let mut layout = None;

        let output = ctx.run_ui(Default::default(), |ui| {
            egui::Grid::new("account_editor_alignment_test")
                .num_columns(2)
                .spacing([16.0, 10.0])
                .show(ui, |ui| {
                    let email_label = account_editor_field_label(ui, "Email");
                    let email = ui.add_sized(
                        [ACCOUNT_EDITOR_FIELD_WIDTH, ACCOUNT_EDITOR_CONTROL_HEIGHT],
                        egui::TextEdit::singleline(&mut username),
                    );
                    ui.end_row();

                    let password_label = account_editor_field_label(ui, "Password");
                    let password_response = secure_password_editor(
                        ui,
                        &mut password,
                        password_editor_id("alignment-test"),
                        "Saved password",
                        false,
                        ACCOUNT_EDITOR_FIELD_WIDTH,
                    );
                    let password_outer = password_response
                        .field
                        .rect
                        .union(password_response.visibility.rect);
                    layout = Some((
                        email_label.rect,
                        email.rect,
                        password_label.rect,
                        password_outer,
                    ));
                    ui.end_row();
                });
        });

        let (email_label, email, password_label, password) = layout.unwrap();
        assert_eq!(email_label.left(), password_label.left());
        assert_eq!(email.size(), egui::vec2(332.0, 28.0));
        assert_eq!(password.size(), email.size());
        assert_eq!(email.left(), password.left());
        assert_eq!(
            email.left() - email_label.left(),
            ACCOUNT_EDITOR_LABEL_WIDTH + 16.0
        );
        assert_eq!(
            password.left() - password_label.left(),
            ACCOUNT_EDITOR_LABEL_WIDTH + 16.0
        );
        assert_eq!(email_label.center().y, email.center().y);
        assert_eq!(password_label.center().y, password.center().y);

        let email_text_origin = output
            .shapes
            .iter()
            .find_map(|shape| find_text_origin(&shape.shape, "Email"))
            .expect("Email label must be painted");
        let password_text_origin = output
            .shapes
            .iter()
            .find_map(|shape| find_text_origin(&shape.shape, "Password"))
            .expect("Password label must be painted");
        assert_eq!(email_text_origin.x, email_label.left());
        assert_eq!(password_text_origin.x, password_label.left());
        assert_eq!(email_text_origin.x, password_text_origin.x);
    }

    #[test]
    fn password_editor_caret_tracks_the_painted_mask_end_without_length_drift() {
        let outer = egui::Rect::from_min_size(
            egui::pos2(100.0, 20.0),
            egui::vec2(ACCOUNT_EDITOR_FIELD_WIDTH, ACCOUNT_EDITOR_CONTROL_HEIGHT),
        );
        let (field, _) = password_editor_regions(outer);
        let text_start = field.left() + 12.0;

        for painted_width in [6.25, 62.5, 187.5] {
            let painted = egui::Rect::from_min_size(
                egui::pos2(text_start, field.top() + 4.0),
                egui::vec2(painted_width, 16.0),
            );

            assert_eq!(
                password_editor_cursor_x(field, painted, false),
                painted.right()
            );
        }

        let hint = egui::Rect::from_min_size(
            egui::pos2(text_start, field.top() + 4.0),
            egui::vec2(180.0, 16.0),
        );
        assert_eq!(password_editor_cursor_x(field, hint, true), text_start);

        let overflowing_mask = egui::Rect::from_min_size(
            egui::pos2(text_start, field.top() + 4.0),
            egui::vec2(400.0, 16.0),
        );
        assert_eq!(
            password_editor_cursor_x(field, overflowing_mask, false),
            field.right() - 5.0
        );
    }

    #[test]
    fn closing_password_editor_removes_state_and_focus() {
        let ctx = egui::Context::default();
        let id = password_editor_id("account-1");
        egui::text_edit::TextEditState::default().store(&ctx, id);
        ctx.memory_mut(|memory| memory.request_focus(id));

        forget_password_editor_state(&ctx, id);

        assert!(egui::text_edit::TextEditState::load(&ctx, id).is_none());
        assert!(!ctx.memory(|memory| memory.has_focus(id)));

        let visibility_id = password_visibility_id(id);
        ctx.memory_mut(|memory| memory.request_focus(visibility_id));
        forget_password_editor_state(&ctx, id);
        assert!(!ctx.memory(|memory| memory.has_focus(visibility_id)));
    }

    #[test]
    fn password_editor_lifecycle_wires_stable_state_cleanup() {
        assert_eq!(
            password_editor_id("account-1"),
            password_editor_id("account-1")
        );
        assert_ne!(
            password_editor_id("account-1"),
            password_editor_id("account-2")
        );

        let implementation = include_str!("accounts.rs");
        let editor_start = implementation
            .find("fn show_account_editor(")
            .expect("account editor start");
        let editor_end = implementation[editor_start..]
            .find("enum AccountActionIcon")
            .map(|offset| editor_start + offset)
            .expect("account editor end");
        let editor = &implementation[editor_start..editor_end];
        let editor_without_whitespace = editor.split_whitespace().collect::<String>();

        assert!(editor.contains("secure_password_editor("));
        assert!(!editor.contains("egui::TextEdit::singleline(&mut *app.temp_password)"));
        assert!(editor_without_whitespace.contains("password_response.visibility"));
        assert!(editor.contains("app.show_password = !app.show_password;"));
        assert!(editor.contains("password_response.field.request_focus();"));
        assert!(editor.contains("ui.ctx().request_repaint();"));
        assert!(editor
            .contains("forget_password_editor_state(ui.ctx(), password_editor_id(&account.id));"));
        assert!(editor.contains("clear_temp_password(app);"));
        assert!(editor.contains("app.show_password = false;"));

        let secure_editor_start = implementation
            .find("fn secure_password_editor(")
            .expect("secure password editor start");
        let secure_editor_end = implementation[secure_editor_start..]
            .find("fn password_editor_display(")
            .map(|offset| secure_editor_start + offset)
            .expect("secure password editor end");
        let secure_editor = &implementation[secure_editor_start..secure_editor_end];
        assert!(secure_editor.contains("with_clip_rect"));
        assert!(secure_editor.contains("password_editor_regions(rect)"));
        assert!(
            secure_editor.contains("password_visibility_button(ui, visibility_rect, id, reveal)")
        );
        assert!(secure_editor.contains("egui::accesskit::Role::PasswordInput"));
        assert!(secure_editor.contains("builder.clear_value();"));
        assert!(!secure_editor.contains("WidgetInfo::text_edit"));
    }

    #[test]
    fn email_keyboard_focus_paste_and_return_preserve_the_draft() {
        let ctx = egui::Context::default();
        let mut app = account_test_app(AppConfig::default());
        let mut draft = Account::new("one@example.test");
        let render = |draft: &mut Account, app: &mut AutoLoginApp, events| {
            let _ = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    assert!(!super::account_editor_contents(ui, app, draft, true));
                },
            );
        };
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        render(&mut draft, &mut app, vec![]);
        render(&mut draft, &mut app, vec![key(egui::Key::Tab)]);
        render(&mut draft, &mut app, vec![egui::Event::Text("!".into())]);
        assert_eq!(draft.username, "one@example.test!");
        render(&mut draft, &mut app, vec![key(egui::Key::ArrowLeft)]);
        render(&mut draft, &mut app, vec![key(egui::Key::Enter)]);
        assert!(ctx.memory(|memory| memory.focused().is_none()));
        render(&mut draft, &mut app, vec![key(egui::Key::Tab)]);
        render(
            &mut draft,
            &mut app,
            vec![egui::Event::Paste("X\r\nY\nZ\rW".into())],
        );
        assert_eq!(draft.username, "one@example.testX  Y Z W!");
        render(&mut draft, &mut app, vec![key(egui::Key::Tab)]);
        let password_id = password_editor_id(&draft.id);
        assert!(ctx.memory(|memory| memory.has_focus(password_id)));
        render(
            &mut draft,
            &mut app,
            vec![egui::Event::Text("A".into()), key(egui::Key::Enter)],
        );
        assert!(ctx.memory(|memory| memory.has_focus(password_id)));
        render(&mut draft, &mut app, vec![egui::Event::Text("B".into())]);
        assert_eq!(app.temp_password.as_str(), "AB");
    }

    fn config_with_account(has_saved_password: bool) -> AppConfig {
        let mut account = Account::new("user@example.com");
        account.id = "account-1".to_string();
        account.has_saved_password = has_saved_password;
        AppConfig {
            accounts: vec![account],
            ..AppConfig::default()
        }
    }
}
