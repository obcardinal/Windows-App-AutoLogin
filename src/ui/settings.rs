use crate::app::{
    AutoLoginApp, BackgroundMutationExecutor, SettingsMutationGuard,
    CONFIG_MUTATION_RECOVERY_REASON,
};
use crate::autostart;
#[cfg(target_os = "macos")]
use crate::macos_mcp_clients::Provider;
use crate::models::{AppConfig, AppSettings, FIXED_POLL_INTERVAL_SECS};
use crate::single_instance::{self, MonitorControlCommand};
use crate::storage::{
    config_write_committed, is_pending_storage_operation_in_progress,
    pending_storage_recovery_user_status, storage_mode_migration_error_requires_recovery,
    StorageModeMigration,
};
use crate::ui::{theme, toggle};
use eframe::egui;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;
use tracing::warn;

const SETTINGS_CARD_PADDING: i8 = 9;

const SETTINGS_BEGIN_FAILED_REASON: &str =
    "Configuration controls are unavailable because the monitor could not pause safely. Restart the app to try again.";
const SETTINGS_CANCEL_FAILED_REASON: &str =
    "Configuration controls are unavailable because the failed save could not be cancelled safely. Restart the app before changing settings.";
const SETTINGS_RELOAD_FAILED_REASON: &str =
    "Configuration controls are unavailable because the monitor could not confirm the current configuration. Restart the app before changing settings again.";
const SETTINGS_JOB_DISCONNECTED_REASON: &str =
    "Configuration controls are unavailable because the background save did not finish safely. Restart the app before changing settings again.";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct QueuedSettingsIntent {
    auto_start: Option<bool>,
    start_minimized: Option<bool>,
    hide_menu_bar_icon: Option<bool>,
    show_menu_diagnostics: Option<bool>,
    close_connection_center_after_connect: Option<bool>,
    require_password_prompt_focus: Option<bool>,
    #[cfg(target_os = "macos")]
    mcp_clients: Vec<(Provider, bool)>,
    use_keyring: Option<bool>,
}

impl QueuedSettingsIntent {
    fn record_changes(&mut self, before: &AppSettings, after: &AppSettings) {
        if before.auto_start != after.auto_start {
            self.auto_start = Some(after.auto_start);
        }
        if before.start_minimized != after.start_minimized {
            self.start_minimized = Some(after.start_minimized);
        }
        if before.hide_menu_bar_icon != after.hide_menu_bar_icon {
            self.hide_menu_bar_icon = Some(after.hide_menu_bar_icon);
        }
        if before.show_menu_diagnostics != after.show_menu_diagnostics {
            self.show_menu_diagnostics = Some(after.show_menu_diagnostics);
        }
        if before.close_connection_center_after_connect
            != after.close_connection_center_after_connect
        {
            self.close_connection_center_after_connect =
                Some(after.close_connection_center_after_connect);
        }
        #[cfg(target_os = "macos")]
        for client in Provider::ALL {
            let enabled = after.mcp_client_enabled(client);
            if before.mcp_client_enabled(client) != enabled {
                self.mcp_clients.retain(|(saved, _)| *saved != client);
                self.mcp_clients.push((client, enabled));
            }
        }
        if before.use_keyring != after.use_keyring {
            self.use_keyring = Some(after.use_keyring);
        }
        if before.require_password_prompt_focus != after.require_password_prompt_focus {
            self.require_password_prompt_focus = Some(after.require_password_prompt_focus);
        }
    }

    fn infer_unrecorded_changes(&mut self, requested: &AppSettings, latest: &AppSettings) {
        if self.auto_start.is_none() && requested.auto_start != latest.auto_start {
            self.auto_start = Some(latest.auto_start);
        }
        if self.start_minimized.is_none() && requested.start_minimized != latest.start_minimized {
            self.start_minimized = Some(latest.start_minimized);
        }
        if self.hide_menu_bar_icon.is_none()
            && requested.hide_menu_bar_icon != latest.hide_menu_bar_icon
        {
            self.hide_menu_bar_icon = Some(latest.hide_menu_bar_icon);
        }
        if self.show_menu_diagnostics.is_none()
            && requested.show_menu_diagnostics != latest.show_menu_diagnostics
        {
            self.show_menu_diagnostics = Some(latest.show_menu_diagnostics);
        }
        if self.close_connection_center_after_connect.is_none()
            && requested.close_connection_center_after_connect
                != latest.close_connection_center_after_connect
        {
            self.close_connection_center_after_connect =
                Some(latest.close_connection_center_after_connect);
        }
        #[cfg(target_os = "macos")]
        for client in Provider::ALL {
            let enabled = latest.mcp_client_enabled(client);
            if requested.mcp_client_enabled(client) != enabled
                && !self.mcp_clients.iter().any(|(saved, _)| *saved == client)
            {
                self.mcp_clients.push((client, enabled));
            }
        }
        if self.use_keyring.is_none() && requested.use_keyring != latest.use_keyring {
            self.use_keyring = Some(latest.use_keyring);
        }
        if self.require_password_prompt_focus.is_none()
            && requested.require_password_prompt_focus != latest.require_password_prompt_focus
        {
            self.require_password_prompt_focus = Some(latest.require_password_prompt_focus);
        }
    }

    fn apply_to(&self, authoritative: &AppSettings) -> AppSettings {
        let mut rebased = authoritative.clone();
        if let Some(value) = self.auto_start {
            rebased.auto_start = value;
        }
        if let Some(value) = self.start_minimized {
            rebased.start_minimized = value;
        }
        if let Some(value) = self.hide_menu_bar_icon {
            rebased.hide_menu_bar_icon = value;
        }
        if let Some(value) = self.show_menu_diagnostics {
            rebased.show_menu_diagnostics = value;
        }
        if let Some(value) = self.close_connection_center_after_connect {
            rebased.close_connection_center_after_connect = value;
        }
        #[cfg(target_os = "macos")]
        for &(client, enabled) in &self.mcp_clients {
            rebased.set_mcp_client_enabled(client, enabled);
        }
        if let Some(value) = self.use_keyring {
            rebased.use_keyring = value;
        }
        if let Some(value) = self.require_password_prompt_focus {
            rebased.require_password_prompt_focus = value;
        }
        rebased.poll_interval_secs = FIXED_POLL_INTERVAL_SECS;
        rebased
    }
}

pub(crate) struct PendingSettingsSave {
    receiver: Receiver<SettingsSaveCompletion>,
    requested_settings: AppSettings,
    queued_intent: QueuedSettingsIntent,
    local_sync_required: bool,
    refresh_passwords_required: bool,
}

#[cfg(test)]
impl PendingSettingsSave {
    pub(crate) fn inert_for_test() -> Self {
        let (sender, receiver) = mpsc::sync_channel(1);
        std::mem::forget(sender);
        Self {
            receiver,
            requested_settings: AppSettings::default(),
            queued_intent: QueuedSettingsIntent::default(),
            local_sync_required: false,
            refresh_passwords_required: false,
        }
    }
}

enum SettingsSaveCompletion {
    BeginFailed,
    Finished {
        result: SettingsSaveTransactionResult,
        recovery_pending: bool,
        recovery_signal_confirmed: bool,
        blocked_reason: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
enum SettingsSection {
    #[default]
    System,
    #[cfg(target_os = "macos")]
    WindowsApp,
    Security,
    #[cfg(target_os = "macos")]
    Integrations,
    #[cfg(target_os = "macos")]
    TwoFactor,
}

impl SettingsSection {
    const TABS: &'static [(Self, &'static str)] = &[
        (Self::System, "System"),
        #[cfg(target_os = "macos")]
        (Self::WindowsApp, "Windows App"),
        (Self::Security, "Security"),
        #[cfg(target_os = "macos")]
        (Self::Integrations, "Integrations"),
        #[cfg(target_os = "macos")]
        (Self::TwoFactor, "2FA"),
    ];
}

fn section_picker(ui: &mut egui::Ui) -> SettingsSection {
    let id = egui::Id::new("selected_settings_section");
    let current = ui
        .data(|data| data.get_temp::<SettingsSection>(id))
        .unwrap_or_default();
    let selected = theme::section_switcher(ui, SettingsSection::TABS, current);
    if selected != current {
        ui.data_mut(|data| data.insert_temp(id, selected));
        ui.ctx().request_discard("settings section changed");
    }
    selected
}

pub fn show(ui: &mut egui::Ui, app: &mut AutoLoginApp) -> f32 {
    let content_top = ui.cursor().top();
    #[cfg(target_os = "macos")]
    if let Some(height) = crate::ui::iphone_sign_in::show_if_open(ui) {
        app.telegram_settings.leave();
        return height;
    }

    let selected = section_picker(ui);
    #[cfg(target_os = "macos")]
    let clients_id = egui::Id::new("installed_mcp_clients");
    #[cfg(target_os = "macos")]
    if selected != SettingsSection::Integrations {
        ui.data_mut(|data| data.remove::<Vec<Provider>>(clients_id));
    }
    ui.add_space(4.0);
    #[cfg(target_os = "macos")]
    if selected != SettingsSection::TwoFactor {
        app.telegram_settings.leave();
    }
    let section_body = egui::ScrollArea::vertical()
        .id_salt(("settings_scroll", selected))
        .auto_shrink([false, true])
        .show(ui, |ui| match selected {
            SettingsSection::System => preference_card(ui, app, system_preferences),
            #[cfg(target_os = "macos")]
            SettingsSection::WindowsApp => preference_card(ui, app, |ui, settings| {
                let hint = "Your remote desktop stays open.";
                let changed = preference_switch(
                    ui,
                    &mut settings.close_connection_center_after_connect,
                    "Close device list after connecting",
                    hint,
                );
                preference_hint(ui, hint);
                changed
            }),
            SettingsSection::Security => preference_card(ui, app, |ui, settings| {
                let hint = "When off, passwords use an encrypted local file. Its key stays in the system credential store.";
                let changed = preference_switch(
                    ui,
                    &mut settings.use_keyring,
                    "Use system secure storage",
                    hint,
                );
                preference_hint(ui, hint);
                #[cfg(target_os = "macos")]
                let changed = {
                    row_divider(ui);
                    preference_switch(
                        ui,
                        &mut settings.require_password_prompt_focus,
                        "Only autofill when Windows App is in front",
                        "When off, AutoLogin can fill a verified password prompt while you work in another app.",
                    ) || changed
                };
                changed
            }),
            #[cfg(target_os = "macos")]
            SettingsSection::Integrations => preference_card(ui, app, |ui, settings| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::same(SETTINGS_CARD_PADDING))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            ui.label("Local MCP server");
                            super::accounts::info_button(
                                ui,
                                "What to ask your AI assistant",
                                "Ask your AI assistant to open a VM by company name. It matches the name to the domain in your account email.",
                                &[
                                    ("Open a desktop", "Open the Contoso VM."),
                                    (
                                        "List available accounts",
                                        "Which Windows App accounts can I open?",
                                    ),
                                ],
                            );
                        });
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new("Starts when a client connects.").small().color(theme::MUTED));
                    });
                let clients = ui.data_mut(|data| data
                    .get_temp_mut_or_insert_with(clients_id, Provider::detected).clone());
                let mut changed = false;
                for &client in &clients {
                    row_divider(ui);
                    let mut enabled = settings.mcp_client_enabled(client);
                    if preference_switch(ui, &mut enabled, client.title(), "Connect this client to AutoLogin.") {
                        settings.set_mcp_client_enabled(client, enabled);
                        changed = true;
                    }
                }
                let missing = Provider::ALL
                    .into_iter()
                    .filter(|client| !clients.contains(client))
                    .map(Provider::title)
                    .collect::<Vec<_>>();
                if !missing.is_empty() {
                    row_divider(ui);
                    ui.add_space(f32::from(SETTINGS_CARD_PADDING));
                    preference_hint(ui, &format!("Supported apps not found on this Mac: {}", missing.join(", ")));
                }
                changed
            }),
            #[cfg(target_os = "macos")]
            SettingsSection::TwoFactor => {
                section(ui, "DEVICES", crate::ui::iphone_sign_in::summary);
                ui.add_space(12.0);
                section(ui, "NOTIFICATIONS", |ui| {
                    let closing = app.window_closing_mutations_disabled_reason().is_some();
                    ui.add_enabled_ui(!closing, |ui| app.telegram_settings.show(ui));
                });
            }
        });
    section_body.inner_rect.top() - content_top + section_body.content_size.y
}

fn preference_card(
    ui: &mut egui::Ui,
    app: &mut AutoLoginApp,
    contents: impl FnOnce(&mut egui::Ui, &mut AppSettings) -> bool,
) {
    let reason = settings_disabled_reason(app);
    if let Some(reason) = reason.as_deref() {
        ui.label(egui::RichText::new(reason).small().color(theme::MUTED));
    }
    let before = app.settings_draft.clone();
    let response = ui.add_enabled_ui(reason.is_none(), |ui| {
        settings_card(ui, egui::Margin::ZERO, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            contents(ui, &mut app.settings_draft)
        })
    });
    if let Some(reason) = reason {
        response.response.on_disabled_hover_text(reason);
    }
    if response.inner {
        queue_or_start_background_save(app, ui.ctx(), &before);
    }
}

fn system_preferences(ui: &mut egui::Ui, settings: &mut AppSettings) -> bool {
    let mut changed = preference_switch(
        ui,
        &mut settings.auto_start,
        "Open at Login",
        "Start Windows App AutoLogin when you sign in.",
    );
    row_divider(ui);
    changed |= preference_switch(
        ui,
        &mut settings.start_minimized,
        "Hide main window at launch",
        "Start in the background when you open the app.",
    );
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        row_divider(ui);
        let label = if cfg!(target_os = "windows") {
            "Hide system tray icon"
        } else {
            "Hide menu bar icon"
        };
        let hint = "To restore the icon, reopen the app and turn this off.";
        changed |= preference_switch(ui, &mut settings.hide_menu_bar_icon, label, hint);
        preference_hint(ui, hint);
    }
    row_divider(ui);
    changed |= preference_switch(
        ui,
        &mut settings.show_menu_diagnostics,
        "Show diagnostic info in menu",
        "Include password storage status and the last fill result in the menu.",
    );
    changed
}

fn preference_switch(ui: &mut egui::Ui, value: &mut bool, label: &str, hint: &str) -> bool {
    // Align the visible track with the divider while retaining its larger click target.
    let hit_padding = ((toggle::SWITCH_SIZE.x - toggle::SWITCH_TRACK_SIZE.x) * 0.5) as i8;
    egui::Frame::new()
        .inner_margin(egui::Margin {
            right: SETTINGS_CARD_PADDING - hit_padding,
            ..egui::Margin::symmetric(SETTINGS_CARD_PADDING, 0)
        })
        .show(ui, |ui| {
            toggle::labeled_switch(ui, value, true, label, hint, 36.0, |_| {})
        })
        .inner
}

fn preference_hint(ui: &mut egui::Ui, hint: &str) {
    egui::Frame::new()
        .inner_margin(egui::Margin {
            top: 0,
            ..egui::Margin::same(SETTINGS_CARD_PADDING)
        })
        .show(ui, |ui| {
            ui.add(egui::Label::new(egui::RichText::new(hint).small().color(theme::MUTED)).wrap());
        });
}

fn row_divider(ui: &mut egui::Ui) {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(SETTINGS_CARD_PADDING, 0))
        .show(ui, |ui| ui.add(egui::Separator::default().spacing(1.0)));
}

fn settings_disabled_reason(app: &AutoLoginApp) -> Option<String> {
    app.settings_mutations_disabled_reason().map(str::to_string)
}

fn queue_or_start_background_save(
    app: &mut AutoLoginApp,
    ctx: &egui::Context,
    settings_before_input: &AppSettings,
) {
    let latest_settings = app.settings_draft.clone();
    if let Some(pending) = app.pending_settings_save.as_mut() {
        pending
            .queued_intent
            .record_changes(settings_before_input, &latest_settings);
        ctx.request_repaint();
        return;
    }
    // An account toggle owns the durable configuration mutation lease, but it
    // must not freeze the Settings UI. Keep the latest visible draft as the
    // coalescing queue; the account completion path starts one rebased save.
    if app.account_toggle_in_progress() {
        ctx.request_repaint();
        return;
    }
    start_background_save(app, ctx);
}

pub(crate) fn start_queued_background_save_after_account_toggle(
    app: &mut AutoLoginApp,
    ctx: &egui::Context,
    local_sync_required: bool,
    refresh_passwords_required: bool,
) -> bool {
    if app.settings_draft == app.config.settings {
        return false;
    }
    start_background_save_with_deferred_sync(
        app,
        ctx,
        local_sync_required,
        refresh_passwords_required,
    )
}

fn start_background_save(app: &mut AutoLoginApp, ctx: &egui::Context) {
    if app.pending_settings_save.is_some() {
        ctx.request_repaint();
        return;
    }
    if settings_disabled_reason(app).is_some() {
        app.settings_draft = app.config.settings.clone();
        return;
    }
    start_background_save_with_deferred_sync(app, ctx, false, false);
}

fn start_background_save_with_deferred_sync(
    app: &mut AutoLoginApp,
    ctx: &egui::Context,
    local_sync_required: bool,
    refresh_passwords_required: bool,
) -> bool {
    // The visible draft is the coalescing queue. A click during an active save
    // updates it immediately; the completion path rebases those newer fields
    // onto the authoritative result and starts at most one follow-up save.
    if app.pending_settings_save.is_some() {
        ctx.request_repaint();
        return false;
    }
    if app.settings_save_fail_closed_reason().is_some() {
        app.settings_draft = app.config.settings.clone();
        return false;
    }
    let executor = match app.background_mutation_executor() {
        Ok(executor) => executor,
        Err(error) => {
            warn!(%error, "The background settings executor is unavailable");
            // A terminal executor failure must discard every queued mutation.
            // Otherwise Save/Delete intents (including Zeroizing passwords)
            // keep close/quit waiting forever even though no successor can run.
            app.queued_account_transactions.clear();
            app.queued_account_toggles.clear();
            app.settings_draft = app.config.settings.clone();
            app.set_settings_changes_blocked_reason(Some(
                SETTINGS_JOB_DISCONNECTED_REASON.to_string(),
            ));
            return false;
        }
    };
    let Some(settings_mutation) = app.reserve_background_settings_mutation() else {
        app.settings_draft = app.config.settings.clone();
        return false;
    };
    let mutation_begin = app.prepare_background_settings_mutation_begin();
    let current_config = app.config.clone();
    let settings_draft = app.settings_draft.clone();
    let settings_window_mode = app.settings_window_mode();
    let repaint = ctx.clone();
    let receiver = match submit_settings_save_worker(
        executor,
        move || {
            run_settings_save_job(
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
                move || persist_settings(&current_config, settings_draft),
                move || signal_storage_recovery_block(settings_window_mode),
            )
        },
        repaint,
    ) {
        Ok(receiver) => receiver,
        Err(error) => {
            warn!(%error, "Could not submit the background settings save");
            app.queued_account_transactions.clear();
            app.queued_account_toggles.clear();
            app.settings_draft = app.config.settings.clone();
            app.status_message = None;
            app.reject_background_mutation_submission(
                local_sync_required,
                refresh_passwords_required,
            );
            ctx.request_repaint();
            return false;
        }
    };

    app.pending_settings_save = Some(PendingSettingsSave {
        receiver,
        requested_settings: app.settings_draft.clone(),
        queued_intent: QueuedSettingsIntent::default(),
        local_sync_required,
        refresh_passwords_required,
    });
    app.keep_window_open_for_pending_settings_save(ctx);
    ctx.request_repaint();
    true
}

fn submit_settings_save_worker<J>(
    executor: BackgroundMutationExecutor,
    job: J,
    repaint: egui::Context,
) -> std::io::Result<Receiver<SettingsSaveCompletion>>
where
    J: FnOnce() -> SettingsSaveCompletion + Send + 'static,
{
    let (sender, receiver) = mpsc::sync_channel(1);
    executor.try_submit(move || {
        let completion = job();
        let _ = sender.send(completion);
        repaint.request_repaint();
    })?;
    Ok(receiver)
}

fn run_settings_save_job<B, R, V, T, S>(
    mut settings_mutation: SettingsMutationGuard,
    settings_window_mode: bool,
    begin: B,
    reload: R,
    verify_storage_recovery_clear: V,
    transaction: T,
    signal_recovery_block: S,
) -> SettingsSaveCompletion
where
    B: FnOnce() -> anyhow::Result<()>,
    R: FnOnce() -> anyhow::Result<()>,
    V: FnOnce() -> bool,
    T: FnOnce() -> SettingsSaveTransactionResult,
    S: FnOnce() -> anyhow::Result<()>,
{
    if let Err(error) = begin() {
        warn!(%error, "The background settings save could not establish monitor quiescence");
        settings_mutation.finish_unacknowledged_begin();
        return SettingsSaveCompletion::BeginFailed;
    }
    settings_mutation.mark_begin_acknowledged();

    // From here a panic or disconnected result channel must leave the
    // supervisor paused. A verified clean transaction rejection explicitly
    // cancels below; Drop is deliberately fail-closed for every other path.
    settings_mutation.mark_fail_closed();
    let result = transaction();
    let recovery_pending = result.recovery_pending || !verify_storage_recovery_clear();

    if !result.applied && !recovery_pending {
        let blocked_reason = settings_mutation
            .cancel_verified_abort()
            .err()
            .map(|error| {
                warn!(%error, "A rejected background settings save could not be cancelled safely");
                SETTINGS_CANCEL_FAILED_REASON.to_string()
            });
        return SettingsSaveCompletion::Finished {
            result,
            recovery_pending,
            recovery_signal_confirmed: true,
            blocked_reason,
        };
    }

    if !result.applied {
        settings_mutation.mark_commit_started();
        let recovery_signal_confirmed = signal_recovery_block()
            .map_err(|error| {
                warn!(%error, "The rejected background settings save could not confirm the recovery block to every owner");
            })
            .is_ok();
        return SettingsSaveCompletion::Finished {
            result,
            recovery_pending: true,
            recovery_signal_confirmed,
            blocked_reason: Some(CONFIG_MUTATION_RECOVERY_REASON.to_string()),
        };
    }

    settings_mutation.mark_commit_started();
    let mut recovery_signal_confirmed = true;
    let blocked_reason = if recovery_pending {
        if let Err(error) = signal_recovery_block() {
            warn!(%error, "The background settings save could not confirm the recovery block to every owner");
            recovery_signal_confirmed = false;
        }
        Some(CONFIG_MUTATION_RECOVERY_REASON.to_string())
    } else if settings_window_mode && result.applied {
        reload().err().map(|error| {
            warn!(%error, "The background settings save committed, but supervisor reload acknowledgement failed");
            SETTINGS_RELOAD_FAILED_REASON.to_string()
        })
    } else {
        None
    };

    SettingsSaveCompletion::Finished {
        result,
        recovery_pending,
        recovery_signal_confirmed,
        blocked_reason,
    }
}

pub(crate) fn signal_storage_recovery_block(settings_window_mode: bool) -> anyhow::Result<()> {
    let persist_result = crate::storage::mark_storage_recovery_blocked();
    let signal_result = if settings_window_mode {
        single_instance::request_monitor_command(MonitorControlCommand::StorageRecoveryBlocked)
    } else {
        Ok(())
    };
    persist_result.and(signal_result)
}

pub(crate) fn poll_background_save(app: &mut AutoLoginApp, ctx: &egui::Context) {
    poll_background_save_with_recovery(
        app,
        ctx,
        start_background_save_with_deferred_sync,
        crate::ui::accounts::start_queued_background_account_work,
        AutoLoginApp::start_background_storage_recovery_signal,
    );
}

#[cfg(test)]
fn poll_background_save_with<S>(app: &mut AutoLoginApp, ctx: &egui::Context, mut start_follow_up: S)
where
    S: FnMut(&mut AutoLoginApp, &egui::Context, bool, bool) -> bool,
{
    poll_background_save_with_recovery(
        app,
        ctx,
        &mut start_follow_up,
        |_, _, _, _| false,
        AutoLoginApp::start_background_storage_recovery_signal,
    );
}

fn poll_background_save_with_recovery<S, A, B>(
    app: &mut AutoLoginApp,
    ctx: &egui::Context,
    mut start_follow_up: S,
    mut start_account_follow_up: A,
    mut begin_recovery_block: B,
) where
    S: FnMut(&mut AutoLoginApp, &egui::Context, bool, bool) -> bool,
    A: FnMut(&mut AutoLoginApp, &egui::Context, bool, bool) -> bool,
    B: FnMut(&mut AutoLoginApp, &egui::Context),
{
    let completion = match app
        .pending_settings_save
        .as_ref()
        .map(|pending| pending.receiver.try_recv())
    {
        None => return,
        Some(Err(TryRecvError::Empty)) => {
            ctx.request_repaint_after(Duration::from_millis(50));
            return;
        }
        Some(Err(TryRecvError::Disconnected)) => None,
        Some(Ok(completion)) => Some(completion),
    };
    let pending = app
        .pending_settings_save
        .take()
        .expect("a completed settings save must still be pending");
    let requested_settings = pending.requested_settings;
    let mut queued_intent = pending.queued_intent;
    let inherited_local_sync_required = pending.local_sync_required;
    let inherited_refresh_passwords_required = pending.refresh_passwords_required;
    let latest_settings_draft = app.settings_draft.clone();
    queued_intent.infer_unrecorded_changes(&requested_settings, &latest_settings_draft);

    let Some(completion) = completion else {
        app.queued_account_transactions.clear();
        app.queued_account_toggles.clear();
        app.set_settings_changes_blocked_reason(Some(SETTINGS_JOB_DISCONNECTED_REASON.to_string()));
        begin_recovery_block(app, ctx);
        return;
    };
    match completion {
        SettingsSaveCompletion::BeginFailed => {
            app.queued_account_transactions.clear();
            app.queued_account_toggles.clear();
            app.set_settings_changes_blocked_reason(Some(SETTINGS_BEGIN_FAILED_REASON.to_string()));
        }
        SettingsSaveCompletion::Finished {
            result,
            recovery_pending,
            recovery_signal_confirmed,
            blocked_reason,
        } => {
            let applied = result.applied;
            let storage_mode_changed = result.storage_mode_changed;
            let status = result.status;
            let local_sync_required = inherited_local_sync_required || applied;
            let refresh_passwords_required =
                inherited_refresh_passwords_required || (applied && storage_mode_changed);
            app.config = result.config;
            app.set_settings_changes_blocked_reason(blocked_reason);
            if recovery_pending {
                app.queued_account_transactions.clear();
                app.queued_account_toggles.clear();
                app.settings_draft = latest_settings_draft.clone();
                app.apply_background_storage_recovery_block();
                if !recovery_signal_confirmed {
                    begin_recovery_block(app, ctx);
                }
            } else if app.settings_save_fail_closed_reason().is_none() {
                app.settings_draft = rebase_latest_settings_intent(
                    &requested_settings,
                    &latest_settings_draft,
                    &queued_intent,
                    &result.settings_draft,
                );
                // Account Save/Delete/toggle intents are discrete accepted
                // actions. Give their FIFO the next lease before another
                // coalesced Settings successor so repeated checkbox clicks
                // cannot starve an accepted account transaction.
                let account_follow_up_started = start_account_follow_up(
                    app,
                    ctx,
                    local_sync_required,
                    refresh_passwords_required,
                );
                let account_follow_up_waiting = app.account_toggle_in_progress();
                let settings_follow_up_started = !account_follow_up_started
                    && !account_follow_up_waiting
                    && app.settings_draft != app.config.settings
                    && start_follow_up(app, ctx, local_sync_required, refresh_passwords_required);
                if !account_follow_up_started
                    && !account_follow_up_waiting
                    && !settings_follow_up_started
                    && !app.settings_window_mode()
                {
                    app.sync_background_saved_config_to_local_worker(refresh_passwords_required);
                }
            } else {
                // A fail-closed save invalidates queued intent. A verified
                // clean rejection reaches the branch above, where only an
                // explicit newer field intent may start a successor.
                app.queued_account_transactions.clear();
                app.queued_account_toggles.clear();
                app.settings_draft = latest_settings_draft;
            }
            if !status.trim().is_empty() {
                app.set_status(status);
            }
        }
    }
}

fn rebase_latest_settings_intent(
    requested: &AppSettings,
    latest: &AppSettings,
    queued_intent: &QueuedSettingsIntent,
    authoritative: &AppSettings,
) -> AppSettings {
    let mut queued_intent = queued_intent.clone();
    queued_intent.infer_unrecorded_changes(requested, latest);
    queued_intent.apply_to(authoritative)
}

#[derive(Debug, Clone)]
struct SettingsSaveTransactionResult {
    config: AppConfig,
    settings_draft: AppSettings,
    status: String,
    applied: bool,
    storage_mode_changed: bool,
    recovery_pending: bool,
}

fn persist_settings(config: &AppConfig, draft: AppSettings) -> SettingsSaveTransactionResult {
    let result = save_settings_transaction(
        config,
        draft,
        autostart::set_enabled,
        crate::storage::begin_storage_mode_migration_journal,
        crate::storage::migrate_storage_mode,
        crate::storage::save_config,
        crate::storage::rollback_storage_mode_migration,
        crate::storage::commit_storage_mode_migration,
        crate::storage::clear_pending_storage_operation,
        crate::storage::mark_storage_recovery_blocked,
    );
    #[cfg(target_os = "macos")]
    let result = sync_changed_mcp_clients(&config.settings, result, crate::sync_mcp_registrations);
    result
}

#[cfg(target_os = "macos")]
fn sync_changed_mcp_clients(
    previous: &AppSettings,
    mut result: SettingsSaveTransactionResult,
    sync: impl FnOnce(&AppSettings, &[Provider]) -> Vec<String>,
) -> SettingsSaveTransactionResult {
    if !result.applied {
        return result;
    }
    let settings = &result.config.settings;
    let changed = Provider::ALL
        .into_iter()
        .filter(|&client| {
            let enabled = settings.mcp_client_enabled(client);
            previous.mcp_client_enabled(client) != enabled && (!result.recovery_pending || !enabled)
        })
        .collect::<Vec<_>>();
    if changed.is_empty() {
        return result;
    }
    let errors = sync(settings, &changed);
    if !errors.is_empty() {
        if !result.status.is_empty() {
            result.status.push(' ');
        }
        result.status.push_str("Could not update MCP settings. ");
        result.status.push_str(&errors.join(" "));
    }
    result
}

/// Use the same quiescence, journal and recovery protocol for AppKit's serial command worker.
#[cfg(target_os = "macos")]
pub(crate) fn save_from_native(
    config: &AppConfig,
    draft: AppSettings,
) -> (AppConfig, String, bool) {
    let result = run_settings_save_job(
        SettingsMutationGuard::for_supervised_native_worker(),
        true,
        single_instance::request_settings_mutation_begin,
        single_instance::request_config_reload,
        || {
            matches!(
                crate::storage::pending_storage_recovery_is_clear(),
                Ok(true)
            ) && matches!(crate::storage::storage_recovery_block_is_clear(), Ok(true))
        },
        || persist_native_settings_if_current(config, draft, crate::read_full_ui_config()),
        || signal_storage_recovery_block(true),
    );
    match result {
        SettingsSaveCompletion::BeginFailed => {
            crate::ui::accounts::native::block_mutations_for(
                SETTINGS_BEGIN_FAILED_REASON.to_owned(),
                false,
            );
            (config.clone(), String::new(), false)
        }
        SettingsSaveCompletion::Finished {
            result,
            blocked_reason,
            recovery_pending,
            recovery_signal_confirmed,
        } => {
            if let Some(reason) = blocked_reason {
                crate::ui::accounts::native::block_mutations_for(reason, recovery_pending);
            }
            // Clean rejections and post-commit failures each supply the same
            // authoritative settings and the same message as the Rust UI.
            (
                result.config,
                result.status,
                recovery_pending && !recovery_signal_confirmed,
            )
        }
    }
}

#[cfg(target_os = "macos")]
fn persist_native_settings_if_current(
    previous: &AppConfig,
    draft: AppSettings,
    current: anyhow::Result<crate::StartupConfig>,
) -> SettingsSaveTransactionResult {
    let Ok(current) = current else {
        return rejected_with_recovery_pending(
            previous,
            previous.settings.clone(),
            "Could not read the saved settings. Try again.".into(),
            false,
        );
    };
    if !current.storage_recovery_ready || current.config != *previous {
        return rejected_with_config(
            current.config,
            draft,
            "Configuration changed. Reopen Settings and try again.".into(),
            !current.storage_recovery_ready,
        );
    }
    persist_settings(&current.config, draft)
}

#[allow(clippy::too_many_arguments)]
fn save_settings_transaction<A, J, M, S, R, C, X, B>(
    current_config: &AppConfig,
    settings_draft: AppSettings,
    mut set_autostart_op: A,
    mut begin_storage_journal_op: J,
    mut migrate_storage_op: M,
    mut save_config_op: S,
    mut rollback_storage_op: R,
    mut commit_storage_op: C,
    mut clear_storage_journal_op: X,
    mut mark_recovery_blocked_op: B,
) -> SettingsSaveTransactionResult
where
    A: FnMut(bool) -> anyhow::Result<()>,
    J: FnMut(&[crate::models::Account], bool, bool) -> anyhow::Result<()>,
    M: FnMut(&[crate::models::Account], bool, bool) -> anyhow::Result<StorageModeMigration>,
    S: FnMut(&AppConfig) -> anyhow::Result<()>,
    R: FnMut(&StorageModeMigration) -> anyhow::Result<usize>,
    C: FnMut(&StorageModeMigration) -> anyhow::Result<usize>,
    X: FnMut() -> anyhow::Result<()>,
    B: FnMut() -> anyhow::Result<()>,
{
    let previous_settings = current_config.settings.clone();
    let mut next_config = current_config.clone();
    next_config.settings = settings_draft;
    next_config.settings.poll_interval_secs = FIXED_POLL_INTERVAL_SECS;
    let storage_mode_changed = next_config.settings.use_keyring != previous_settings.use_keyring;
    let auto_start_changed = next_config.settings.auto_start != previous_settings.auto_start;

    let storage_journal_started = if storage_mode_changed {
        if let Err(e) = begin_storage_journal_op(
            &current_config.accounts,
            previous_settings.use_keyring,
            next_config.settings.use_keyring,
        ) {
            let recovery_pending = is_pending_storage_operation_in_progress(&e);
            persist_settings_recovery_block_if_needed(
                recovery_pending,
                &mut mark_recovery_blocked_op,
            );
            return rejected_with_recovery_pending(
                current_config,
                previous_settings,
                storage_prepare_failure_status(
                    &e,
                    "Storage mode was left unchanged.",
                    "Failed to prepare password storage migration. Storage mode was left unchanged.",
                ),
                recovery_pending,
            );
        }
        true
    } else {
        false
    };

    let storage_migration = if storage_mode_changed {
        match migrate_storage_op(
            &current_config.accounts,
            previous_settings.use_keyring,
            next_config.settings.use_keyring,
        ) {
            Ok(migration) => Some(migration),
            Err(e) => {
                let recovery_required = storage_mode_migration_error_requires_recovery(&e);
                warn!(
                    error = %e,
                    recovery_required,
                    old_storage = storage_mode_label(previous_settings.use_keyring),
                    new_storage = storage_mode_label(next_config.settings.use_keyring),
                    "Password storage migration failed"
                );
                let journal_cleared = !recovery_required
                    && clear_storage_journal_after_terminal_result(
                        storage_journal_started,
                        &mut clear_storage_journal_op,
                    );
                let recovery_pending = recovery_required || !journal_cleared;
                let status = if recovery_pending {
                    pending_storage_recovery_user_status("Storage mode was left unchanged.")
                } else {
                    "Failed to change password storage. Storage mode was left unchanged."
                        .to_string()
                };
                persist_settings_recovery_block_if_needed(
                    recovery_pending,
                    &mut mark_recovery_blocked_op,
                );
                return rejected_with_recovery_pending(
                    current_config,
                    previous_settings,
                    status,
                    recovery_pending,
                );
            }
        }
    } else {
        None
    };

    let mut config_durability_warning = match save_config_op(&next_config) {
        Ok(()) => false,
        Err(e) if config_write_committed(&e) => {
            warn!(error = %e, "Settings config replacement committed, but durability confirmation failed");
            true
        }
        Err(_) => {
            if let Some(migration) = &storage_migration {
                if let Err(rollback_error) = rollback_storage_op(migration) {
                    let _ = rollback_error;
                    persist_settings_recovery_block_if_needed(true, &mut mark_recovery_blocked_op);
                    return rejected_with_recovery_pending(
                        current_config,
                        previous_settings,
                        "Failed to save settings, and storage rollback could not be confirmed. Passwords may need manual cleanup.".to_string(),
                        true,
                    );
                }
            }
            let journal_cleared = clear_storage_journal_after_terminal_result(
                storage_journal_started,
                &mut clear_storage_journal_op,
            );
            persist_settings_recovery_block_if_needed(
                !journal_cleared,
                &mut mark_recovery_blocked_op,
            );
            return rejected_with_recovery_pending(
                current_config,
                previous_settings,
                if journal_cleared {
                    "Failed to save settings. Storage mode was left unchanged.".to_string()
                } else {
                    pending_storage_recovery_user_status("Storage mode was left unchanged.")
                },
                !journal_cleared,
            );
        }
    };

    let mut status_parts = Vec::new();
    let mut recovery_pending = false;
    if auto_start_changed {
        if let Err(e) = set_autostart_op(next_config.settings.auto_start) {
            warn!(
                error = %e,
                previous_auto_start = previous_settings.auto_start,
                attempted_auto_start = next_config.settings.auto_start,
                "Failed to update Open at Login after saving settings"
            );
            next_config.settings.auto_start = previous_settings.auto_start;
            status_parts.push("Open at Login could not be updated.".to_string());
            match save_config_op(&next_config) {
                Ok(()) => config_durability_warning = false,
                Err(rollback_error) if config_write_committed(&rollback_error) => {
                    config_durability_warning = true;
                    warn!(error = %rollback_error, previous_auto_start = previous_settings.auto_start, "Open at Login config rollback committed, but durability confirmation failed");
                }
                Err(rollback_error) => {
                    warn!(
                        error = %rollback_error,
                        previous_auto_start = previous_settings.auto_start,
                        "Failed to persist Open at Login rollback after update failure"
                    );
                    status_parts.push(
                        "Open at Login settings rollback could not be confirmed; startup repair will re-check the system state."
                            .to_string(),
                    );
                }
            }
        }
    }

    if let Some(migration) = &storage_migration {
        if config_durability_warning {
            recovery_pending = true;
            // Deleting the old backend would be unsafe if a crash re-exposed
            // the previous config. The journal is deliberately retained.
            status_parts.push(
                "Disk durability could not be confirmed. Old password storage cleanup remains pending and will retry on next launch."
                    .to_string(),
            );
        } else if let Err(e) = commit_storage_op(migration) {
            recovery_pending = true;
            warn!(
                error = %e,
                old_storage = storage_mode_label(previous_settings.use_keyring),
                new_storage = storage_mode_label(next_config.settings.use_keyring),
                "Old password storage cleanup failed after migration; keeping verified new storage mode"
            );
            status_parts.push(storage_cleanup_warning(
                previous_settings.use_keyring,
                next_config.settings.use_keyring,
            ));
        } else if !clear_storage_journal_after_terminal_result(
            storage_journal_started,
            &mut clear_storage_journal_op,
        ) {
            recovery_pending = true;
            status_parts.push(
                "Password storage recovery journal removal could not be durably confirmed; auto-login remains blocked until a fresh startup verifies recovery."
                    .to_string(),
            );
        }
    } else if config_durability_warning {
        status_parts.push(
            "Disk durability could not be confirmed; the current state will be checked on next launch."
                .to_string(),
        );
    }

    let status = status_parts.join(" ");
    persist_settings_recovery_block_if_needed(recovery_pending, &mut mark_recovery_blocked_op);

    SettingsSaveTransactionResult {
        settings_draft: next_config.settings.clone(),
        config: next_config,
        status,
        applied: true,
        storage_mode_changed,
        recovery_pending,
    }
}

fn persist_settings_recovery_block_if_needed<B>(recovery_pending: bool, mark: &mut B)
where
    B: FnMut() -> anyhow::Result<()>,
{
    if recovery_pending {
        if let Err(error) = mark() {
            warn!(
                error = %error,
                "Failed to persist password storage recovery block before returning a recovery-pending result"
            );
        }
    }
}

fn rejected_with_recovery_pending(
    current_config: &AppConfig,
    settings_draft: AppSettings,
    status: String,
    recovery_pending: bool,
) -> SettingsSaveTransactionResult {
    rejected_with_config(
        current_config.clone(),
        settings_draft,
        status,
        recovery_pending,
    )
}

fn rejected_with_config(
    config: AppConfig,
    settings_draft: AppSettings,
    status: String,
    recovery_pending: bool,
) -> SettingsSaveTransactionResult {
    SettingsSaveTransactionResult {
        config,
        settings_draft,
        status,
        applied: false,
        storage_mode_changed: false,
        recovery_pending,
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

fn clear_storage_journal_after_terminal_result<X>(
    started: bool,
    clear_storage_journal_op: &mut X,
) -> bool
where
    X: FnMut() -> anyhow::Result<()>,
{
    if !started {
        return true;
    }
    match clear_storage_journal_op() {
        Ok(()) => true,
        Err(e) => {
            warn!(
                error = %e,
                "Failed to clear pending storage operation journal after terminal transaction result"
            );
            false
        }
    }
}

fn storage_mode_label(use_keyring: bool) -> &'static str {
    if use_keyring {
        "system secure storage"
    } else {
        "encrypted fallback file"
    }
}

fn storage_cleanup_warning(from_use_keyring: bool, to_use_keyring: bool) -> String {
    format!(
        "Passwords were moved to {}, but some old {} cleanup is still pending and will retry on next launch. Stored credential changes are blocked until recovery completes.",
        storage_mode_label(to_use_keyring),
        storage_mode_label(from_use_keyring),
    )
}

#[cfg(target_os = "macos")]
pub(super) fn section(ui: &mut egui::Ui, title: &str, add_contents: impl FnOnce(&mut egui::Ui)) {
    if !title.is_empty() {
        ui.label(theme::section_label(title));
    }
    settings_card(ui, egui::Margin::same(SETTINGS_CARD_PADDING), add_contents);
}

fn settings_card<R>(
    ui: &mut egui::Ui,
    margin: egui::Margin,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    theme::compact_frame()
        .inner_margin(margin)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.visuals_mut().widgets.noninteractive.bg_stroke.color =
                theme::STROKE.gamma_multiply(0.70);
            add_contents(ui)
        })
        .inner
}

#[cfg(test)]
mod tests {
    use super::{
        poll_background_save, poll_background_save_with, poll_background_save_with_recovery,
        queue_or_start_background_save, rebase_latest_settings_intent, run_settings_save_job,
        save_settings_transaction, settings_disabled_reason, submit_settings_save_worker,
        PendingSettingsSave, QueuedSettingsIntent, SettingsSaveCompletion,
        SettingsSaveTransactionResult, SETTINGS_JOB_DISCONNECTED_REASON,
    };
    use crate::app::{AutoLoginApp, CONFIG_MUTATION_RECOVERY_REASON};
    use crate::background::{WorkerCommand, WorkerInvalidator, WorkerQuiescenceAck};
    use crate::models::{Account, AppConfig, AppSettings, FIXED_POLL_INTERVAL_SECS};
    use crate::storage::{storage_mode_migration_recovery_required_error, StorageModeMigration};
    use eframe::egui;
    use std::cell::{Cell, RefCell};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{channel, sync_channel, TryRecvError};
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::sync::mpsc::channel as tokio_channel;

    #[cfg(target_os = "macos")]
    #[test]
    fn native_settings_preserve_visible_accounts_when_final_read_fails() {
        let mut config = AppConfig::default();
        config.accounts.push(Account::new("fixture@example.test"));
        let mut draft = config.settings.clone();
        draft.start_minimized = !draft.start_minimized;
        let result = super::persist_native_settings_if_current(
            &config,
            draft,
            Err(anyhow::anyhow!("Fixture read failure")),
        );
        assert_eq!(result.config, config);
        assert_eq!(result.settings_draft, config.settings);
        assert!(!result.applied);
        assert!(!result.recovery_pending);
        let blocked = super::persist_native_settings_if_current(
            &config,
            config.settings.clone(),
            Ok(crate::StartupConfig {
                config: config.clone(),
                storage_recovery_ready: false,
            }),
        );
        assert!(!blocked.applied && blocked.recovery_pending);
    }

    #[test]
    fn settings_navigation_switches_visible_preferences_without_saving() {
        let ctx = egui::Context::default();
        crate::ui::theme::apply(&ctx);
        let mut app = settings_test_app(false);
        let mut render = |events| {
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(crate::app::MIN_MAIN_WINDOW_WIDTH, 480.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    super::show(ui, &mut app);
                },
            );
            output
                .shapes
                .into_iter()
                .filter_map(|shape| match shape.shape {
                    egui::Shape::Text(text) => Some((
                        text.galley.text().to_owned(),
                        text.visual_bounding_rect().center(),
                    )),
                    _ => None,
                })
                .collect::<std::collections::HashMap<_, _>>()
        };
        let system = render(vec![]);
        assert!(system.contains_key("Open at Login"));
        assert!(!system.contains_key("Use system secure storage"));
        let tabs = super::SettingsSection::TABS;
        for pair in tabs.windows(2) {
            let left = system[pair[0].1];
            let right = system[pair[1].1];
            assert!(
                left.x < right.x && (left.y - right.y).abs() < 3.0,
                "unexpected tab centers {left:?}, {right:?}"
            );
        }
        #[cfg(target_os = "macos")]
        assert_eq!(tabs.last().unwrap().1, "2FA");
        let pos = system["Security"];
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        render(vec![egui::Event::PointerMoved(pos), button(true)]);
        render(vec![button(false)]);
        let security = render(vec![]);
        assert!(security.contains_key("Use system secure storage"));
        assert_eq!(
            security.contains_key("Only autofill when Windows App is in front"),
            cfg!(target_os = "macos")
        );
        assert!(!security.contains_key("Open at Login"));
        assert!(app.pending_settings_save.is_none());
        assert_eq!(app.settings_draft, app.config.settings);
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    fn system_card_aligns_switches_labels_and_dividers_when_the_hint_wraps() {
        for width in [crate::app::MIN_MAIN_WINDOW_WIDTH, 250.0] {
            let ctx = egui::Context::default();
            crate::ui::theme::apply(&ctx);
            let mut app = settings_test_app(false);
            let frame = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 450.0),
                    )),
                    ..Default::default()
                },
                |ui| super::preference_card(ui, &mut app, super::system_preferences),
            );
            let mut tracks = Vec::new();
            let mut dividers = Vec::new();
            let mut labels = Vec::new();
            let mut inner = None;
            for clipped in &frame.shapes {
                match &clipped.shape {
                    egui::Shape::Rect(r) if r.stroke.color == crate::ui::theme::STROKE => {
                        inner = Some(r.rect.shrink(r.stroke.width));
                    }
                    egui::Shape::Rect(r) if r.rect.size() == super::toggle::SWITCH_TRACK_SIZE => {
                        tracks.push(r.rect);
                    }
                    egui::Shape::LineSegment { points, .. } => dividers.push(*points),
                    egui::Shape::Text(text) => {
                        assert!(clipped.clip_rect.contains_rect(text.visual_bounding_rect()));
                        labels.push(text);
                    }
                    _ => {}
                }
            }
            let inner = inner.expect("settings card border");
            let inset = inner.shrink(9.0);
            assert_eq!(tracks.len(), 4);
            assert_eq!(tracks[0].top(), inset.top());
            assert_eq!(tracks[3].bottom(), inset.bottom());
            assert!(tracks.iter().all(|track| track.right() == inset.right()));
            assert_eq!(labels.len(), 5);
            assert!(labels.iter().all(|text| text.pos.x == inset.left()));
            assert_eq!(dividers.len(), 3);
            assert!(dividers
                .iter()
                .all(|[left, right]| left.x == inset.left() && right.x == inset.right()));
            let hint = labels
                .iter()
                .find(|text| text.galley.text().starts_with("To restore the icon"))
                .unwrap();
            assert_eq!(hint.galley.rows.len() > 1, width == 250.0);
            let hint_bounds = hint.visual_bounding_rect();
            assert!(inner.contains_rect(hint_bounds));
            assert!(tracks[2].bottom() < hint_bounds.top());
            assert!(hint_bounds.bottom() < dividers[2][0].y);
        }
    }

    #[test]
    fn only_the_enabled_switch_changes_a_preference() {
        for enabled in [true, false] {
            for click_label in [true, false] {
                let ctx = egui::Context::default();
                let mut checked = false;
                let frame = |checked: &mut bool, events| {
                    let mut result = None;
                    let input = egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(320.0, 100.0),
                        )),
                        events,
                        ..Default::default()
                    };
                    let _ = ctx.run_ui(input, |ui| {
                        let row = ui.add_enabled_ui(enabled, |ui| {
                            super::preference_switch(ui, checked, "Open at Login", "")
                        });
                        result = Some((row.response.rect, row.inner, *checked));
                    });
                    result.unwrap()
                };
                let (rect, _, _) = frame(&mut checked, vec![]);
                let x = if click_label {
                    rect.left() + 8.0
                } else {
                    rect.right() - 20.0
                };
                let pos = egui::pos2(x, rect.center().y);
                let button = |pressed| egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                let (_, changed, value) = frame(
                    &mut checked,
                    vec![egui::Event::PointerMoved(pos), button(true)],
                );
                assert!(!changed && !value);
                let (_, changed, value) = frame(&mut checked, vec![button(false)]);
                let toggled = enabled && !click_label;
                assert_eq!((changed, value), (toggled, toggled));
                let (_, changed, value) = frame(&mut checked, vec![]);
                assert_eq!((changed, value), (false, toggled));
                if toggled {
                    frame(&mut checked, vec![button(true)]);
                    checked = false;
                    frame(&mut checked, vec![]);
                    let (_, changed, value) = frame(&mut checked, vec![button(false)]);
                    assert!(changed && value, "a held press toggles the refreshed value");
                }
            }
        }
    }

    #[test]
    fn checkbox_save_path_is_background_and_has_no_close_policy() {
        let source = include_str!("settings.rs");
        let save_body = source
            .split_once("fn start_background_save(app: &mut AutoLoginApp")
            .and_then(|(_, tail)| tail.split_once("fn submit_settings_save_worker"))
            .map(|(body, _)| body)
            .expect("background save body must remain inspectable");

        assert!(save_body.contains("submit_settings_save_worker"));
        assert!(save_body.contains("app.keep_window_open_for_pending_settings_save(ctx);"));
        assert!(!save_body.contains("sync_saved_config_to_worker_and_close_settings"));
        assert!(!save_body.contains("ViewportCommand"));
    }

    #[test]
    fn pending_sync_description_is_absent_from_every_configuration_surface() {
        let removed_description = [
            "Configuration controls are temporarily unavailable ",
            "while synchronization is in progress.",
        ]
        .concat();

        assert!(!include_str!("../app.rs").contains(&removed_description));
        assert!(!include_str!("settings.rs").contains(&removed_description));
        assert!(!include_str!("accounts.rs").contains(&removed_description));
    }

    fn settings_test_app(settings_window_mode: bool) -> AutoLoginApp {
        let (worker_tx, _worker_rx) = tokio_channel(8);
        let (_worker_event_tx, worker_event_rx) = tokio_channel(8);
        let (_tray_tx, tray_rx) = channel();
        let mut app = AutoLoginApp::new(
            worker_tx,
            WorkerInvalidator::new().pause_latch(),
            tray_rx,
            worker_event_rx,
            AppConfig::default(),
            settings_window_mode,
            crate::models::Tab::Settings,
        );
        app.status_message = None;
        app
    }

    fn clean_settings_result(start_minimized: bool) -> SettingsSaveTransactionResult {
        let mut config = AppConfig::default();
        config.settings.start_minimized = start_minimized;
        SettingsSaveTransactionResult {
            settings_draft: config.settings.clone(),
            config,
            status: String::new(),
            applied: true,
            storage_mode_changed: false,
            recovery_pending: false,
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mcp_registration_follows_only_committed_client_changes() {
        use crate::macos_mcp_clients::Provider;
        let before = AppSettings::default();
        let mut saved = clean_settings_result(false);
        saved.config.settings.mcp_cursor_enabled = false;
        let r = super::sync_changed_mcp_clients(&before, saved.clone(), |settings, clients| {
            assert_eq!(clients, [Provider::Cursor]);
            assert!(!settings.mcp_cursor_enabled);
            vec!["Cursor: configuration is read-only.".into()]
        });
        assert!(r.applied && !r.config.settings.mcp_cursor_enabled);
        assert!(r.status.contains("Cursor"));
        let never = |_: &AppSettings, _: &[Provider]| panic!("unexpected registration");
        super::sync_changed_mcp_clients(&saved.config.settings, saved.clone(), never);
        saved.applied = false;
        super::sync_changed_mcp_clients(&before, saved.clone(), never);
        let mut recovering = clean_settings_result(false);
        recovering.recovery_pending = true;
        super::sync_changed_mcp_clients(&saved.config.settings, recovering, never);
    }

    fn pending_save(
        receiver: std::sync::mpsc::Receiver<SettingsSaveCompletion>,
        requested_settings: AppSettings,
    ) -> PendingSettingsSave {
        PendingSettingsSave {
            receiver,
            requested_settings,
            queued_intent: QueuedSettingsIntent::default(),
            local_sync_required: false,
            refresh_passwords_required: false,
        }
    }

    #[test]
    fn blocking_begin_keeps_the_ui_owner_free_to_queue_latest_intent() {
        let mut app = settings_test_app(false);
        let guard = app
            .reserve_background_settings_mutation()
            .expect("test mutation must be reserved");
        let (begin_started_tx, begin_started_rx) = channel();
        let (release_begin_tx, release_begin_rx) = channel();

        let ctx = egui::Context::default();
        let receiver = submit_settings_save_worker(
            app.background_mutation_executor().unwrap(),
            move || {
                run_settings_save_job(
                    guard,
                    true,
                    move || {
                        begin_started_tx.send(()).unwrap();
                        release_begin_rx.recv().unwrap();
                        Ok(())
                    },
                    || Ok(()),
                    || true,
                    || clean_settings_result(true),
                    || Ok(()),
                )
            },
            ctx.clone(),
        )
        .expect("worker thread must start");
        app.pending_settings_save = Some(pending_save(receiver, app.settings_draft.clone()));

        begin_started_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("background begin must start without blocking the owner");
        assert!(matches!(
            app.pending_settings_save
                .as_ref()
                .map(|pending| pending.receiver.try_recv()),
            Some(Err(TryRecvError::Empty))
        ));

        let before = app.settings_draft.clone();
        app.settings_draft.auto_start = true;
        queue_or_start_background_save(&mut app, &ctx, &before);

        assert!(app.settings_draft.auto_start);
        assert_eq!(
            app.pending_settings_save
                .as_ref()
                .and_then(|pending| pending.queued_intent.auto_start),
            Some(true)
        );
        assert!(app.status_message.is_none());

        release_begin_tx.send(()).unwrap();
        let pending = app
            .pending_settings_save
            .take()
            .expect("the original worker must remain the only active save");
        assert!(matches!(
            pending.receiver.recv_timeout(Duration::from_secs(1)),
            Ok(SettingsSaveCompletion::Finished { .. })
        ));
    }

    #[test]
    fn local_background_job_waits_for_quiescence_before_transaction() {
        let (worker_tx, mut worker_rx) = tokio_channel(8);
        let (_worker_event_tx, worker_event_rx) = tokio_channel(8);
        let (_tray_tx, tray_rx) = channel();
        let pause_latch = WorkerInvalidator::new().pause_latch();
        let mut app = AutoLoginApp::new(
            worker_tx,
            pause_latch.clone(),
            tray_rx,
            worker_event_rx,
            AppConfig::default(),
            false,
            crate::models::Tab::Settings,
        );
        let guard = app
            .reserve_background_settings_mutation()
            .expect("test mutation must be reserved");
        let begin = app.prepare_background_settings_mutation_begin();
        let pause_epoch = pause_latch.current_epoch();
        let (transaction_started_tx, transaction_started_rx) = channel();

        let completion = submit_settings_save_worker(
            app.background_mutation_executor().unwrap(),
            move || {
                run_settings_save_job(
                    guard,
                    false,
                    move || begin.wait_for_quiescence(),
                    || panic!("a local save must not request a supervisor reload"),
                    || true,
                    move || {
                        transaction_started_tx.send(()).unwrap();
                        clean_settings_result(true)
                    },
                    || panic!("a clean local save must not signal recovery"),
                )
            },
            egui::Context::default(),
        )
        .expect("settings worker must start");

        assert!(pause_latch.is_paused());
        let WorkerCommand::Quiesce {
            request_id,
            acknowledgement,
        } = worker_rx
            .blocking_recv()
            .expect("quiescence must be queued")
        else {
            panic!("expected local worker quiescence request");
        };
        assert_eq!(request_id, pause_epoch);
        assert!(transaction_started_rx.try_recv().is_err());
        assert!(matches!(completion.try_recv(), Err(TryRecvError::Empty)));

        acknowledgement
            .send(WorkerQuiescenceAck { request_id })
            .unwrap();
        transaction_started_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("transaction must start after quiescence acknowledgement");
        assert!(matches!(
            completion.recv_timeout(Duration::from_secs(1)),
            Ok(SettingsSaveCompletion::Finished { .. })
        ));
    }

    #[test]
    fn pending_save_keeps_all_controls_interactive_while_serializing_commits() {
        let mut app = settings_test_app(false);
        let (_sender, receiver) = sync_channel(1);
        app.pending_settings_save = Some(pending_save(receiver, app.settings_draft.clone()));

        assert_eq!(settings_disabled_reason(&app), None);
        assert!(app.account_mutations_ready());
        assert_eq!(app.config_mutations_disabled_reason(), None);
        assert!(app.account_transaction_ready());

        let settings_before_input = app.settings_draft.clone();
        app.settings_draft.start_minimized = true;
        queue_or_start_background_save(&mut app, &egui::Context::default(), &settings_before_input);

        assert!(app.settings_draft.start_minimized);
        assert!(app.pending_settings_save.is_some());
        assert!(app.status_message.is_none());
    }

    #[test]
    fn fail_closed_reason_takes_precedence_over_pending_account_reason() {
        let mut app = settings_test_app(false);
        let (_sender, receiver) = sync_channel(1);
        app.pending_settings_save = Some(pending_save(receiver, app.settings_draft.clone()));
        app.set_settings_changes_blocked_reason(Some(SETTINGS_JOB_DISCONNECTED_REASON.to_string()));

        assert_eq!(
            settings_disabled_reason(&app).as_deref(),
            Some(SETTINGS_JOB_DISCONNECTED_REASON)
        );
        assert_eq!(
            app.config_mutations_disabled_reason(),
            Some(SETTINGS_JOB_DISCONNECTED_REASON)
        );
        assert!(!app.account_mutations_ready());
    }

    #[test]
    fn verified_clean_rejection_cancels_exactly_once() {
        let mut app = settings_test_app(false);
        let cancel_count = Arc::new(AtomicUsize::new(0));
        let count_for_cancel = cancel_count.clone();
        let guard = app
            .reserve_background_settings_mutation_with_cancel(move || {
                count_for_cancel.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .expect("test mutation must be reserved");
        let rejected = SettingsSaveTransactionResult {
            config: AppConfig::default(),
            settings_draft: AppSettings::default(),
            status: "Failed to save settings.".to_string(),
            applied: false,
            storage_mode_changed: false,
            recovery_pending: false,
        };

        let completion = run_settings_save_job(
            guard,
            true,
            || Ok(()),
            || panic!("a rejected transaction must not reload"),
            || true,
            || rejected,
            || panic!("a clean rejection must not signal recovery"),
        );

        assert!(matches!(
            completion,
            SettingsSaveCompletion::Finished {
                blocked_reason: None,
                ..
            }
        ));
        assert_eq!(cancel_count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn ambiguous_rejection_signals_recovery_and_never_reloads_or_cancels() {
        let mut app = settings_test_app(false);
        let cancel_count = Arc::new(AtomicUsize::new(0));
        let count_for_cancel = cancel_count.clone();
        let guard = app
            .reserve_background_settings_mutation_with_cancel(move || {
                count_for_cancel.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .expect("test mutation must be reserved");
        let recovery_count = Arc::new(AtomicUsize::new(0));
        let count_for_recovery = recovery_count.clone();
        let rejected = SettingsSaveTransactionResult {
            config: AppConfig::default(),
            settings_draft: AppSettings::default(),
            status: "Storage recovery is required.".to_string(),
            applied: false,
            storage_mode_changed: false,
            recovery_pending: true,
        };

        let completion = run_settings_save_job(
            guard,
            true,
            || Ok(()),
            || panic!("an ambiguous rejection must not reload"),
            || false,
            || rejected,
            move || {
                count_for_recovery.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        );

        assert!(matches!(
            completion,
            SettingsSaveCompletion::Finished {
                recovery_pending: true,
                recovery_signal_confirmed: true,
                blocked_reason: Some(_),
                ..
            }
        ));
        assert_eq!(recovery_count.load(Ordering::SeqCst), 1);
        assert_eq!(cancel_count.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn unconfirmed_settings_recovery_signal_is_retried_by_the_ui_owner() {
        let mut app = settings_test_app(true);
        let guard = app
            .reserve_background_settings_mutation_with_cancel(|| Ok(()))
            .expect("test mutation must be reserved");
        let rejected = SettingsSaveTransactionResult {
            config: app.config.clone(),
            settings_draft: app.settings_draft.clone(),
            status: "Storage recovery is required.".to_string(),
            applied: false,
            storage_mode_changed: false,
            recovery_pending: true,
        };
        let completion = run_settings_save_job(
            guard,
            true,
            || Ok(()),
            || panic!("an ambiguous rejection must not reload"),
            || false,
            || rejected,
            || anyhow::bail!("test recovery signal failure"),
        );
        let (sender, receiver) = sync_channel(1);
        sender.send(completion).unwrap();
        app.pending_settings_save = Some(pending_save(receiver, app.settings_draft.clone()));
        let recovery_count = Cell::new(0);

        poll_background_save_with_recovery(
            &mut app,
            &egui::Context::default(),
            |_, _, _, _| panic!("a recovery-pending save must not start a follow-up"),
            |_, _, _, _| panic!("a recovery-pending save must not start an account follow-up"),
            |app, _ctx| {
                recovery_count.set(recovery_count.get() + 1);
                app.apply_background_storage_recovery_block();
            },
        );

        assert_eq!(recovery_count.get(), 1);
        assert!(!app.account_mutations_ready());
    }

    #[test]
    fn successful_completion_reloads_once_and_never_creates_success_status() {
        let mut app = settings_test_app(true);
        let cancel_count = Arc::new(AtomicUsize::new(0));
        let count_for_cancel = cancel_count.clone();
        let guard = app
            .reserve_background_settings_mutation_with_cancel(move || {
                count_for_cancel.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .expect("test mutation must be reserved");
        let reload_count = Arc::new(AtomicUsize::new(0));
        let count_for_reload = reload_count.clone();

        let completion = run_settings_save_job(
            guard,
            true,
            || Ok(()),
            move || {
                count_for_reload.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            || true,
            || clean_settings_result(true),
            || panic!("a clean success must not signal recovery"),
        );
        let (sender, receiver) = sync_channel(1);
        sender.send(completion).unwrap();
        let mut requested_settings = app.config.settings.clone();
        requested_settings.start_minimized = true;
        app.settings_draft = requested_settings.clone();
        app.pending_settings_save = Some(pending_save(receiver, requested_settings));
        app.status_message = None;

        poll_background_save(&mut app, &egui::Context::default());

        assert!(app.config.settings.start_minimized);
        assert!(app.status_message.is_none());
        assert!(app.pending_settings_save.is_none());
        assert_eq!(reload_count.load(Ordering::SeqCst), 1);
        assert_eq!(cancel_count.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn disconnected_save_fails_closed_and_explains_why_controls_are_disabled() {
        let mut app = settings_test_app(true);
        app.settings_draft.start_minimized = true;
        let queued_settings = app.settings_draft.clone();
        let (sender, receiver) = sync_channel(1);
        drop(sender);
        app.pending_settings_save = Some(pending_save(receiver, app.config.settings.clone()));
        let recovery_count = Cell::new(0);

        poll_background_save_with_recovery(
            &mut app,
            &egui::Context::default(),
            |_, _, _, _| panic!("a disconnected save must not start a follow-up"),
            |_, _, _, _| panic!("a disconnected save must not start an account follow-up"),
            |app, _ctx| {
                recovery_count.set(recovery_count.get() + 1);
                app.apply_background_storage_recovery_block();
            },
        );

        assert_eq!(recovery_count.get(), 1);
        assert_eq!(app.settings_draft, queued_settings);
        assert_eq!(
            app.config_mutations_disabled_reason(),
            Some(SETTINGS_JOB_DISCONNECTED_REASON)
        );
        assert!(!app.account_mutations_ready());
    }

    #[test]
    fn stale_completion_preserves_latest_intent_and_starts_one_follow_up() {
        let mut app = settings_test_app(true);
        let mut requested = app.config.settings.clone();
        requested.start_minimized = true;
        let mut latest = requested.clone();
        latest.auto_start = true;
        latest.hide_menu_bar_icon = true;
        latest.show_menu_diagnostics = true;
        app.settings_draft = latest.clone();

        let (sender, receiver) = sync_channel(1);
        sender
            .send(SettingsSaveCompletion::Finished {
                result: clean_settings_result(true),
                recovery_pending: false,
                recovery_signal_confirmed: true,
                blocked_reason: None,
            })
            .unwrap();
        app.pending_settings_save = Some(pending_save(receiver, requested));

        let follow_up_count = std::cell::Cell::new(0);
        poll_background_save_with(&mut app, &egui::Context::default(), |app, _ctx, _, _| {
            follow_up_count.set(follow_up_count.get() + 1);
            assert!(app.config.settings.start_minimized);
            assert!(!app.config.settings.auto_start);
            assert_eq!(app.settings_draft, latest);
            true
        });

        assert_eq!(follow_up_count.get(), 1);
        assert_eq!(app.settings_draft, latest);
        assert!(app.status_message.is_none());
    }

    #[test]
    fn latest_intent_equal_to_completed_target_elides_follow_up() {
        let mut app = settings_test_app(false);
        let mut requested = app.config.settings.clone();
        requested.start_minimized = true;
        app.settings_draft = requested.clone();
        let (sender, receiver) = sync_channel(1);
        sender
            .send(SettingsSaveCompletion::Finished {
                result: clean_settings_result(true),
                recovery_pending: false,
                recovery_signal_confirmed: true,
                blocked_reason: None,
            })
            .unwrap();
        app.pending_settings_save = Some(pending_save(receiver, requested));

        poll_background_save_with(&mut app, &egui::Context::default(), |_, _, _, _| {
            panic!("an unchanged latest target must not start another save")
        });

        assert_eq!(app.settings_draft, app.config.settings);
        assert!(app.pending_settings_save.is_none());
    }

    #[test]
    fn queued_revert_to_original_runs_after_first_target_commits() {
        let mut app = settings_test_app(false);
        let original = app.config.settings.clone();
        let mut requested = original.clone();
        requested.start_minimized = true;
        app.settings_draft = original.clone();
        let (sender, receiver) = sync_channel(1);
        sender
            .send(SettingsSaveCompletion::Finished {
                result: clean_settings_result(true),
                recovery_pending: false,
                recovery_signal_confirmed: true,
                blocked_reason: None,
            })
            .unwrap();
        app.pending_settings_save = Some(pending_save(receiver, requested));

        let follow_up_count = std::cell::Cell::new(0);
        poll_background_save_with(&mut app, &egui::Context::default(), |app, _ctx, _, _| {
            follow_up_count.set(follow_up_count.get() + 1);
            assert!(app.config.settings.start_minimized);
            assert_eq!(app.settings_draft, original);
            true
        });

        assert_eq!(follow_up_count.get(), 1);
        assert_eq!(app.settings_draft, original);
    }

    #[test]
    fn latest_multi_field_intent_rebases_only_fields_changed_during_save() {
        let original = AppSettings::default();
        let mut requested = original.clone();
        requested.auto_start = true;
        requested.start_minimized = true;
        requested.use_keyring = false;

        let mut latest = requested.clone();
        latest.auto_start = false;
        latest.hide_menu_bar_icon = true;
        latest.show_menu_diagnostics = true;
        latest.close_connection_center_after_connect = false;
        latest.require_password_prompt_focus = true;
        #[cfg(target_os = "macos")]
        {
            latest.mcp_cursor_enabled = false;
        }
        latest.use_keyring = true;

        let mut authoritative = requested.clone();
        authoritative.auto_start = false;

        let rebased = rebase_latest_settings_intent(
            &requested,
            &latest,
            &QueuedSettingsIntent::default(),
            &authoritative,
        );

        assert!(!rebased.auto_start);
        assert!(rebased.start_minimized);
        assert!(rebased.hide_menu_bar_icon);
        assert!(rebased.show_menu_diagnostics);
        assert!(!rebased.close_connection_center_after_connect);
        assert!(rebased.require_password_prompt_focus);
        #[cfg(target_os = "macos")]
        assert!(!rebased.mcp_cursor_enabled);
        assert!(rebased.use_keyring);
        assert_eq!(rebased.poll_interval_secs, FIXED_POLL_INTERVAL_SECS);
    }

    #[test]
    fn explicit_toggle_away_and_back_survives_partial_active_result() {
        let requested = AppSettings {
            auto_start: true,
            hide_menu_bar_icon: true,
            close_connection_center_after_connect: true,
            ..AppSettings::default()
        };
        let latest = requested.clone();
        let mut authoritative = requested.clone();
        authoritative.auto_start = false;
        authoritative.hide_menu_bar_icon = false;
        authoritative.close_connection_center_after_connect = false;
        authoritative.show_menu_diagnostics = true;
        let mut queued_intent = QueuedSettingsIntent::default();

        let mut away = requested.clone();
        away.auto_start = false;
        away.hide_menu_bar_icon = false;
        away.close_connection_center_after_connect = false;
        away.show_menu_diagnostics = true;
        queued_intent.record_changes(&requested, &away);
        queued_intent.record_changes(&away, &latest);

        let rebased =
            rebase_latest_settings_intent(&requested, &latest, &queued_intent, &authoritative);

        assert!(rebased.auto_start);
        assert!(rebased.hide_menu_bar_icon);
        assert!(rebased.close_connection_center_after_connect);
        assert!(!rebased.show_menu_diagnostics);
        assert_ne!(rebased, authoritative);
    }

    #[test]
    fn clean_rejection_does_not_retry_the_failed_active_target() {
        let mut app = settings_test_app(false);
        let mut requested = app.config.settings.clone();
        requested.start_minimized = true;
        app.settings_draft = requested.clone();
        let rejected = SettingsSaveTransactionResult {
            config: app.config.clone(),
            settings_draft: app.config.settings.clone(),
            status: "Failed to save settings.".to_string(),
            applied: false,
            storage_mode_changed: false,
            recovery_pending: false,
        };
        let (sender, receiver) = sync_channel(1);
        sender
            .send(SettingsSaveCompletion::Finished {
                result: rejected,
                recovery_pending: false,
                recovery_signal_confirmed: true,
                blocked_reason: None,
            })
            .unwrap();
        app.pending_settings_save = Some(pending_save(receiver, requested));

        poll_background_save_with(&mut app, &egui::Context::default(), |_, _, _, _| {
            panic!("a rejected save must clear queued intent")
        });

        assert_eq!(app.settings_draft, app.config.settings);
        assert_eq!(
            app.status_message
                .as_ref()
                .map(|(message, _)| message.as_str()),
            Some("Failed to save settings.")
        );
    }

    #[test]
    fn clean_local_rejection_releases_authoritative_config_on_original_epoch() {
        let (worker_tx, mut worker_rx) = tokio_channel(8);
        let (_worker_event_tx, worker_event_rx) = tokio_channel(8);
        let (_tray_tx, tray_rx) = channel();
        let pause_latch = WorkerInvalidator::new().pause_latch();
        let mut app = AutoLoginApp::new(
            worker_tx,
            pause_latch.clone(),
            tray_rx,
            worker_event_rx,
            AppConfig::default(),
            false,
            crate::models::Tab::Settings,
        );
        let begin = app.prepare_background_settings_mutation_begin();
        let pause_epoch = pause_latch.current_epoch();
        drop(begin);
        let mut requested = app.config.settings.clone();
        requested.start_minimized = true;
        app.settings_draft = requested.clone();
        let rejected = SettingsSaveTransactionResult {
            config: app.config.clone(),
            settings_draft: app.config.settings.clone(),
            status: "Failed to save settings.".to_string(),
            applied: false,
            storage_mode_changed: false,
            recovery_pending: false,
        };
        let (sender, receiver) = sync_channel(1);
        sender
            .send(SettingsSaveCompletion::Finished {
                result: rejected,
                recovery_pending: false,
                recovery_signal_confirmed: true,
                blocked_reason: None,
            })
            .unwrap();
        app.pending_settings_save = Some(pending_save(receiver, requested));

        poll_background_save_with(&mut app, &egui::Context::default(), |_, _, _, _| {
            panic!("the rejected target must not be retried")
        });

        match worker_rx.try_recv().expect("one final release is required") {
            WorkerCommand::ApplyConfigAndReleasePause {
                settings,
                accounts,
                pause_epoch: released_epoch,
                ..
            } => {
                assert_eq!(released_epoch, pause_epoch);
                assert_eq!(settings, app.config.settings);
                assert_eq!(accounts, app.config.accounts);
            }
            other => panic!("expected one authoritative config release, got {other:?}"),
        }
        assert!(worker_rx.try_recv().is_err());
    }

    #[test]
    fn clean_rejection_preserves_a_distinct_explicit_queued_intent() {
        let mut app = settings_test_app(true);
        let mut requested = app.config.settings.clone();
        requested.start_minimized = true;
        let mut latest = requested.clone();
        latest.auto_start = true;
        app.settings_draft = latest.clone();
        let rejected = SettingsSaveTransactionResult {
            config: app.config.clone(),
            settings_draft: app.config.settings.clone(),
            status: "Failed to save settings.".to_string(),
            applied: false,
            storage_mode_changed: false,
            recovery_pending: false,
        };
        let (sender, receiver) = sync_channel(1);
        sender
            .send(SettingsSaveCompletion::Finished {
                result: rejected,
                recovery_pending: false,
                recovery_signal_confirmed: true,
                blocked_reason: None,
            })
            .unwrap();
        let mut pending = pending_save(receiver, requested.clone());
        pending.queued_intent.record_changes(&requested, &latest);
        app.pending_settings_save = Some(pending);

        let follow_up_count = std::cell::Cell::new(0);
        poll_background_save_with(&mut app, &egui::Context::default(), |app, _, _, _| {
            follow_up_count.set(follow_up_count.get() + 1);
            assert!(!app.settings_draft.start_minimized);
            assert!(app.settings_draft.auto_start);
            true
        });

        assert_eq!(follow_up_count.get(), 1);
        assert!(!app.settings_draft.start_minimized);
        assert!(app.settings_draft.auto_start);
    }

    #[test]
    fn local_worker_receives_only_the_final_coalesced_config() {
        let (worker_tx, mut worker_rx) = tokio_channel(8);
        let (_worker_event_tx, worker_event_rx) = tokio_channel(8);
        let (_tray_tx, tray_rx) = channel();
        let pause_latch = WorkerInvalidator::new().pause_latch();
        let mut app = AutoLoginApp::new(
            worker_tx,
            pause_latch.clone(),
            tray_rx,
            worker_event_rx,
            AppConfig::default(),
            false,
            crate::models::Tab::Settings,
        );
        app.status_message = None;
        let begin = app.prepare_background_settings_mutation_begin();
        let pause_epoch = pause_latch.current_epoch();
        drop(begin);

        let mut first_target = app.config.settings.clone();
        first_target.start_minimized = true;
        let mut latest = first_target.clone();
        latest.auto_start = true;
        app.settings_draft = latest.clone();
        let mut first_result = clean_settings_result(true);
        first_result.storage_mode_changed = true;
        let (sender, receiver) = sync_channel(1);
        sender
            .send(SettingsSaveCompletion::Finished {
                result: first_result,
                recovery_pending: false,
                recovery_signal_confirmed: true,
                blocked_reason: None,
            })
            .unwrap();
        app.pending_settings_save = Some(pending_save(receiver, first_target));

        poll_background_save_with(
            &mut app,
            &egui::Context::default(),
            |app, _, local_sync_required, refresh_passwords_required| {
                assert!(local_sync_required);
                assert!(refresh_passwords_required);
                assert!(worker_rx.try_recv().is_err());

                let mut final_config = app.config.clone();
                final_config.settings = app.settings_draft.clone();
                let final_result = SettingsSaveTransactionResult {
                    settings_draft: final_config.settings.clone(),
                    config: final_config,
                    status: String::new(),
                    applied: true,
                    storage_mode_changed: false,
                    recovery_pending: false,
                };
                let (sender, receiver) = sync_channel(1);
                sender
                    .send(SettingsSaveCompletion::Finished {
                        result: final_result,
                        recovery_pending: false,
                        recovery_signal_confirmed: true,
                        blocked_reason: None,
                    })
                    .unwrap();
                let mut pending = pending_save(receiver, app.settings_draft.clone());
                pending.local_sync_required = local_sync_required;
                pending.refresh_passwords_required = refresh_passwords_required;
                app.pending_settings_save = Some(pending);
                true
            },
        );

        assert!(worker_rx.try_recv().is_err());
        poll_background_save_with(&mut app, &egui::Context::default(), |_, _, _, _| {
            panic!("the final target must drain without another save")
        });

        match worker_rx
            .try_recv()
            .expect("one final worker sync is required")
        {
            WorkerCommand::ApplyConfigAndReleasePause {
                settings,
                refresh_passwords,
                pause_epoch: released_epoch,
                ..
            } => {
                assert_eq!(settings, latest);
                assert!(refresh_passwords);
                assert_eq!(released_epoch, pause_epoch);
            }
            other => panic!("expected one atomic final config apply, got {other:?}"),
        }
        assert!(worker_rx.try_recv().is_err());
    }

    #[test]
    fn start_minimized_checkbox_transaction_saves_both_values_without_other_side_effects() {
        for initial_value in [false, true] {
            let mut config = AppConfig::default();
            config.settings.start_minimized = initial_value;
            let mut draft = config.settings.clone();
            draft.start_minimized = !initial_value;
            let saved_config = RefCell::new(None);

            let result = save_settings_transaction(
                &config,
                draft,
                |_| panic!("start_minimized must not change autostart"),
                |_, _, _| panic!("start_minimized must not start a storage journal"),
                |_, _, _| panic!("start_minimized must not migrate password storage"),
                |next_config| {
                    saved_config.replace(Some(next_config.clone()));
                    Ok(())
                },
                |_| panic!("start_minimized must not roll back password storage"),
                |_| panic!("start_minimized must not commit password storage cleanup"),
                || panic!("start_minimized must not clear a storage journal"),
                || panic!("start_minimized must not mark storage recovery blocked"),
            );

            assert!(result.applied);
            assert!(!result.storage_mode_changed);
            assert!(!result.recovery_pending);
            assert!(result.status.is_empty());
            assert_eq!(result.config.settings.start_minimized, !initial_value);
            assert_eq!(result.settings_draft.start_minimized, !initial_value);
            assert_eq!(
                saved_config
                    .borrow()
                    .as_ref()
                    .map(|saved| saved.settings.start_minimized),
                Some(!initial_value)
            );
        }
    }

    #[test]
    fn recovery_state_disables_every_setting_with_a_specific_reason() {
        let app = settings_test_app(false).with_storage_recovery_state(false);

        assert_eq!(
            settings_disabled_reason(&app).as_deref(),
            Some(CONFIG_MUTATION_RECOVERY_REASON)
        );
        assert!(!app.account_mutations_ready());
    }

    #[test]
    fn storage_mode_commit_cleanup_failure_keeps_new_mode_and_target_passwords() {
        let config = config_with_two_saved_accounts(true);
        let mut draft = config.settings.clone();
        draft.use_keyring = false;
        let events = RefCell::new(Vec::new());

        let result = save_settings_transaction(
            &config,
            draft,
            |_| Ok(()),
            |_, from_use_keyring, to_use_keyring| {
                events
                    .borrow_mut()
                    .push(format!("journal:{from_use_keyring}->{to_use_keyring}"));
                Ok(())
            },
            |_, from_use_keyring, to_use_keyring| {
                events
                    .borrow_mut()
                    .push(format!("migrate:{from_use_keyring}->{to_use_keyring}"));
                Ok(StorageModeMigration::for_test(
                    vec!["account-1".to_string(), "account-2".to_string()],
                    from_use_keyring,
                    to_use_keyring,
                ))
            },
            |next_config| {
                events
                    .borrow_mut()
                    .push(format!("save_config:{}", next_config.settings.use_keyring));
                assert!(!next_config.settings.use_keyring);
                Ok(())
            },
            |_| {
                events.borrow_mut().push("rollback_target".to_string());
                Ok(2)
            },
            |_| {
                events
                    .borrow_mut()
                    .push("commit_source_cleanup".to_string());
                anyhow::bail!("source cleanup failed after account-1")
            },
            || panic!("journal must remain pending until old storage cleanup succeeds"),
            || Ok(()),
        );

        assert!(result.applied);
        assert!(result.storage_mode_changed);
        assert!(result.recovery_pending);
        assert!(!result.config.settings.use_keyring);
        assert!(!result.settings_draft.use_keyring);
        assert_eq!(
            result.config.settings.poll_interval_secs,
            FIXED_POLL_INTERVAL_SECS
        );
        assert!(result.status.contains("will retry on next launch"));
        assert!(result
            .status
            .contains("Stored credential changes are blocked"));
        assert!(result
            .status
            .contains("old system secure storage cleanup is still pending"));
        assert_eq!(
            events.into_inner(),
            vec![
                "journal:true->false",
                "migrate:true->false",
                "save_config:false",
                "commit_source_cleanup"
            ]
        );
    }

    #[test]
    fn storage_mode_config_save_failure_rolls_back_target_migration() {
        let config = config_with_two_saved_accounts(true);
        let mut draft = config.settings.clone();
        draft.use_keyring = false;
        let events = RefCell::new(Vec::new());

        let result = save_settings_transaction(
            &config,
            draft,
            |_| Ok(()),
            |_, _, _| Ok(()),
            |_, from_use_keyring, to_use_keyring| {
                events
                    .borrow_mut()
                    .push(format!("migrate:{from_use_keyring}->{to_use_keyring}"));
                Ok(StorageModeMigration::for_test(
                    vec!["account-1".to_string()],
                    from_use_keyring,
                    to_use_keyring,
                ))
            },
            |next_config| {
                events
                    .borrow_mut()
                    .push(format!("save_config:{}", next_config.settings.use_keyring));
                anyhow::bail!("config write failed")
            },
            |_| {
                events.borrow_mut().push("rollback_target".to_string());
                Ok(1)
            },
            |_| {
                events
                    .borrow_mut()
                    .push("commit_source_cleanup".to_string());
                Ok(1)
            },
            || Ok(()),
            || Ok(()),
        );

        assert!(!result.applied);
        assert!(!result.storage_mode_changed);
        assert!(result.config.settings.use_keyring);
        assert_eq!(result.settings_draft, config.settings);
        assert!(result.status.contains("Failed to save settings"));
        assert!(!result.status.contains("config write failed"));
        assert_eq!(
            events.into_inner(),
            vec![
                "migrate:true->false",
                "save_config:false",
                "rollback_target"
            ]
        );
    }

    #[test]
    fn committed_config_warning_keeps_new_mode_and_defers_destructive_source_cleanup() {
        let config = config_with_two_saved_accounts(true);
        let mut draft = config.settings.clone();
        draft.use_keyring = false;
        let events = RefCell::new(Vec::new());

        let result = save_settings_transaction(
            &config,
            draft,
            |_| Ok(()),
            |_, _, _| {
                events.borrow_mut().push("journal");
                Ok(())
            },
            |_, from_use_keyring, to_use_keyring| {
                events.borrow_mut().push("migrate");
                Ok(StorageModeMigration::for_test(
                    vec!["account-1".to_string()],
                    from_use_keyring,
                    to_use_keyring,
                ))
            },
            |_| {
                events.borrow_mut().push("save_config_committed");
                Err(crate::storage::committed_config_write_test_error())
            },
            |_| panic!("committed config must not roll back target credentials"),
            |_| panic!("old credentials must remain until config durability is confirmed"),
            || panic!("journal must remain for recovery"),
            || Ok(()),
        );

        assert!(result.applied);
        assert!(result.storage_mode_changed);
        assert!(result.recovery_pending);
        assert!(!result.config.settings.use_keyring);
        assert!(result.status.contains("durability could not be confirmed"));
        assert!(result.status.contains("cleanup remains pending"));
        assert_eq!(
            events.into_inner(),
            vec!["journal", "migrate", "save_config_committed"]
        );
    }

    #[test]
    fn storage_mode_journal_wraps_migration_until_commit_cleanup_succeeds() {
        let config = config_with_two_saved_accounts(true);
        let mut draft = config.settings.clone();
        draft.auto_start = true;
        draft.use_keyring = false;
        let events = RefCell::new(Vec::new());

        let result = save_settings_transaction(
            &config,
            draft,
            |enabled| {
                events.borrow_mut().push(format!("autostart:{enabled}"));
                Ok(())
            },
            |_, from_use_keyring, to_use_keyring| {
                events
                    .borrow_mut()
                    .push(format!("journal:{from_use_keyring}->{to_use_keyring}"));
                Ok(())
            },
            |_, from_use_keyring, to_use_keyring| {
                events
                    .borrow_mut()
                    .push(format!("migrate:{from_use_keyring}->{to_use_keyring}"));
                Ok(StorageModeMigration::for_test(
                    vec!["account-1".to_string()],
                    from_use_keyring,
                    to_use_keyring,
                ))
            },
            |next_config| {
                events.borrow_mut().push(format!(
                    "save_config:use_keyring={},auto_start={}",
                    next_config.settings.use_keyring, next_config.settings.auto_start
                ));
                Ok(())
            },
            |_| {
                events.borrow_mut().push("rollback_target".to_string());
                Ok(1)
            },
            |_| {
                events
                    .borrow_mut()
                    .push("commit_source_cleanup".to_string());
                Ok(1)
            },
            || {
                events.borrow_mut().push("journal_clear".to_string());
                Ok(())
            },
            || Ok(()),
        );

        assert!(result.applied);
        assert!(!result.recovery_pending);
        assert_eq!(
            events.into_inner(),
            vec![
                "journal:true->false",
                "migrate:true->false",
                "save_config:use_keyring=false,auto_start=true",
                "autostart:true",
                "commit_source_cleanup",
                "journal_clear"
            ]
        );
    }

    #[test]
    fn journal_clear_ambiguity_propagates_recovery_pending_and_blocks_worker_sync() {
        let config = config_with_two_saved_accounts(true);
        let mut draft = config.settings.clone();
        draft.use_keyring = false;
        let events = RefCell::new(Vec::new());

        let result = save_settings_transaction(
            &config,
            draft,
            |_| Ok(()),
            |_, _, _| {
                events.borrow_mut().push("journal");
                Ok(())
            },
            |_, from_use_keyring, to_use_keyring| {
                events.borrow_mut().push("migrate");
                Ok(StorageModeMigration::for_test(
                    vec!["account-1".to_string(), "account-2".to_string()],
                    from_use_keyring,
                    to_use_keyring,
                ))
            },
            |_| {
                events.borrow_mut().push("save-config");
                Ok(())
            },
            |_| panic!("a committed migration must not roll back"),
            |_| {
                events.borrow_mut().push("cleanup-source");
                Ok(2)
            },
            || {
                events.borrow_mut().push("unlink-committed-fsync-failed");
                anyhow::bail!("journal unlink parent fsync failed")
            },
            || {
                events.borrow_mut().push("mark-recovery-blocked");
                Ok(())
            },
        );

        assert!(result.applied);
        assert!(result.storage_mode_changed);
        assert!(result.recovery_pending);
        assert!(result.applied && result.recovery_pending);
        assert!(result.status.contains("auto-login remains blocked"));
        assert_eq!(
            events.into_inner(),
            vec![
                "journal",
                "migrate",
                "save-config",
                "cleanup-source",
                "unlink-committed-fsync-failed",
                "mark-recovery-blocked"
            ]
        );
    }

    #[test]
    fn storage_migration_failure_without_recovery_clears_journal_and_skips_side_effects() {
        let config = config_with_two_saved_accounts(true);
        let mut draft = config.settings.clone();
        draft.auto_start = true;
        draft.use_keyring = false;
        let events = RefCell::new(Vec::new());

        let result = save_settings_transaction(
            &config,
            draft,
            |enabled| {
                events.borrow_mut().push(format!("autostart:{enabled}"));
                Ok(())
            },
            |_, from_use_keyring, to_use_keyring| {
                events
                    .borrow_mut()
                    .push(format!("journal:{from_use_keyring}->{to_use_keyring}"));
                Ok(())
            },
            |_, from_use_keyring, to_use_keyring| {
                events
                    .borrow_mut()
                    .push(format!("migrate:{from_use_keyring}->{to_use_keyring}"));
                anyhow::bail!("migration failed")
            },
            |_| {
                events.borrow_mut().push("save_config".to_string());
                Ok(())
            },
            |_| {
                events.borrow_mut().push("rollback_target".to_string());
                Ok(1)
            },
            |_| {
                events
                    .borrow_mut()
                    .push("commit_source_cleanup".to_string());
                Ok(1)
            },
            || {
                events.borrow_mut().push("journal_clear".to_string());
                Ok(())
            },
            || Ok(()),
        );

        assert!(!result.applied);
        assert!(!result.storage_mode_changed);
        assert_eq!(result.config.settings, config.settings);
        assert_eq!(result.settings_draft, config.settings);
        assert!(!result.config.settings.auto_start);
        assert!(result.config.settings.use_keyring);
        assert!(!result.settings_draft.auto_start);
        assert!(result.settings_draft.use_keyring);
        assert!(result.status.contains("Failed to change password storage"));
        assert!(!result.status.contains("Open at Login"));
        assert!(!result.status.contains("migration failed"));
        assert_eq!(
            events.into_inner(),
            vec![
                "journal:true->false",
                "migrate:true->false",
                "journal_clear"
            ]
        );
    }

    #[test]
    fn storage_migration_failure_requiring_recovery_keeps_journal_and_skips_side_effects() {
        let config = config_with_two_saved_accounts(true);
        let mut draft = config.settings.clone();
        draft.auto_start = true;
        draft.use_keyring = false;
        let events = RefCell::new(Vec::new());

        let result = save_settings_transaction(
            &config,
            draft,
            |enabled| {
                events.borrow_mut().push(format!("autostart:{enabled}"));
                Ok(())
            },
            |_, from_use_keyring, to_use_keyring| {
                events
                    .borrow_mut()
                    .push(format!("journal:{from_use_keyring}->{to_use_keyring}"));
                Ok(())
            },
            |_, from_use_keyring, to_use_keyring| {
                events
                    .borrow_mut()
                    .push(format!("migrate:{from_use_keyring}->{to_use_keyring}"));
                Err(storage_mode_migration_recovery_required_error(
                    "target cleanup still needs recovery",
                ))
            },
            |_| {
                events.borrow_mut().push("save_config".to_string());
                Ok(())
            },
            |_| {
                events.borrow_mut().push("rollback_target".to_string());
                Ok(1)
            },
            |_| {
                events
                    .borrow_mut()
                    .push("commit_source_cleanup".to_string());
                Ok(1)
            },
            || panic!("journal must remain pending when migration recovery is required"),
            || Ok(()),
        );

        assert!(!result.applied);
        assert!(!result.storage_mode_changed);
        assert_eq!(result.config.settings, config.settings);
        assert_eq!(result.settings_draft, config.settings);
        assert!(result
            .status
            .contains("Password storage recovery is still pending"));
        assert!(result.status.contains("Storage mode was left unchanged"));
        assert!(!result
            .status
            .contains("target cleanup still needs recovery"));
        assert!(!result.status.contains("Open at Login"));
        assert_eq!(
            events.into_inner(),
            vec!["journal:true->false", "migrate:true->false"]
        );
    }

    #[test]
    fn config_save_failure_does_not_touch_autostart() {
        let config = config_with_two_saved_accounts(true);
        let mut draft = config.settings.clone();
        draft.auto_start = true;
        let events = RefCell::new(Vec::new());

        let result = save_settings_transaction(
            &config,
            draft,
            |enabled| {
                events.borrow_mut().push(format!("autostart:{enabled}"));
                Ok(())
            },
            |_, _, _| Ok(()),
            |_, from_use_keyring, to_use_keyring| {
                events
                    .borrow_mut()
                    .push(format!("migrate:{from_use_keyring}->{to_use_keyring}"));
                Ok(StorageModeMigration::for_test(
                    vec!["account-1".to_string()],
                    from_use_keyring,
                    to_use_keyring,
                ))
            },
            |next_config| {
                events.borrow_mut().push(format!(
                    "save_config:auto_start={}",
                    next_config.settings.auto_start
                ));
                anyhow::bail!("config write failed")
            },
            |_| {
                events.borrow_mut().push("rollback_target".to_string());
                Ok(1)
            },
            |_| {
                events
                    .borrow_mut()
                    .push("commit_source_cleanup".to_string());
                Ok(1)
            },
            || Ok(()),
            || Ok(()),
        );

        assert!(!result.applied);
        assert!(!result.storage_mode_changed);
        assert!(!result.config.settings.auto_start);
        assert!(!result.settings_draft.auto_start);
        assert!(result.status.contains("Failed to save settings"));
        assert!(!result.status.contains("Open at Login"));
        assert!(!result.status.contains("config write failed"));
        assert_eq!(events.into_inner(), vec!["save_config:auto_start=true"]);
    }

    #[test]
    fn autostart_failure_reverts_only_open_at_login_and_keeps_storage_change() {
        let config = config_with_two_saved_accounts(true);
        let mut draft = config.settings.clone();
        draft.auto_start = true;
        draft.use_keyring = false;
        let events = RefCell::new(Vec::new());

        let result = save_settings_transaction(
            &config,
            draft,
            |enabled| {
                events.borrow_mut().push(format!("autostart:{enabled}"));
                if enabled {
                    anyhow::bail!("autostart failed")
                } else {
                    Ok(())
                }
            },
            |_, from_use_keyring, to_use_keyring| {
                events
                    .borrow_mut()
                    .push(format!("journal:{from_use_keyring}->{to_use_keyring}"));
                Ok(())
            },
            |_, from_use_keyring, to_use_keyring| {
                events
                    .borrow_mut()
                    .push(format!("migrate:{from_use_keyring}->{to_use_keyring}"));
                Ok(StorageModeMigration::for_test(
                    vec!["account-1".to_string()],
                    from_use_keyring,
                    to_use_keyring,
                ))
            },
            |next_config| {
                events.borrow_mut().push(format!(
                    "save_config:use_keyring={},auto_start={}",
                    next_config.settings.use_keyring, next_config.settings.auto_start
                ));
                Ok(())
            },
            |_| {
                events.borrow_mut().push("rollback_target".to_string());
                Ok(1)
            },
            |_| {
                events
                    .borrow_mut()
                    .push("commit_source_cleanup".to_string());
                Ok(1)
            },
            || {
                events.borrow_mut().push("journal_clear".to_string());
                Ok(())
            },
            || Ok(()),
        );

        assert!(result.applied);
        assert!(result.storage_mode_changed);
        assert!(!result.config.settings.use_keyring);
        assert!(!result.settings_draft.use_keyring);
        assert!(!result.config.settings.auto_start);
        assert!(!result.settings_draft.auto_start);
        assert!(result.status.contains("Open at Login could not be updated"));
        assert!(!result.status.contains("Settings saved"));
        assert_eq!(
            events.into_inner(),
            vec![
                "journal:true->false",
                "migrate:true->false",
                "save_config:use_keyring=false,auto_start=true",
                "autostart:true",
                "save_config:use_keyring=false,auto_start=false",
                "commit_source_cleanup",
                "journal_clear"
            ]
        );
    }

    fn config_with_two_saved_accounts(use_keyring: bool) -> AppConfig {
        let mut settings = AppSettings {
            use_keyring,
            ..AppSettings::default()
        };
        settings.poll_interval_secs = FIXED_POLL_INTERVAL_SECS;

        AppConfig {
            accounts: vec![
                saved_account("account-1", "one@example.com"),
                saved_account("account-2", "two@example.com"),
            ],
            settings,
        }
    }

    fn saved_account(id: &str, username: &str) -> Account {
        let mut account = Account::new(username);
        account.id = id.to_string();
        account.has_saved_password = true;
        account
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn two_factor_scrolls_only_when_its_content_exceeds_the_native_window() {
        use crate::ui::{iphone_sign_in, telegram, theme};

        for scale in [1.0, 2.0] {
            let width = crate::app::MIN_MAIN_WINDOW_WIDTH;
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            theme::apply(&ctx);
            ctx.global_style_mut(|style| style.animation_time = 0.0);
            iphone_sign_in::set_connected_phone_for_test(&ctx);
            ctx.data_mut(|data| {
                data.insert_temp(
                    egui::Id::new("selected_settings_section"),
                    super::SettingsSection::TwoFactor,
                )
            });
            let mut app = settings_test_app(false);
            app.accessibility_status.trusted = true;
            app.telegram_settings = telegram::TelegramSettings::linked_for_test();
            let mut native_frame = eframe::Frame::_new_kittest();
            let mut render = |height, events| {
                let mut input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, height),
                    )),
                    events,
                    ..Default::default()
                };
                input
                    .viewports
                    .get_mut(&egui::ViewportId::ROOT)
                    .unwrap()
                    .native_pixels_per_point = Some(scale);
                ctx.run_ui(input, |ui| eframe::App::ui(&mut app, ui, &mut native_frame))
            };
            let scrollbar = |frame: &egui::FullOutput| {
                let tree = frame.platform_output.accesskit_update.as_ref().unwrap();
                tree.nodes
                    .iter()
                    .any(|(_, node)| node.role() == egui::accesskit::Role::ScrollBar)
            };
            let notification_y = |frame: &egui::FullOutput| {
                frame
                    .shapes
                    .iter()
                    .find_map(|item| match &item.shape {
                        egui::Shape::Text(t) if t.galley.text() == "NOTIFICATIONS" => {
                            Some(t.visual_bounding_rect().center().y)
                        }
                        _ => None,
                    })
                    .expect("visible Notifications heading")
            };
            let initial = render(600.0, vec![]);
            let fitted = initial.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .find_map(|command| match command {
                    egui::ViewportCommand::InnerSize(size) => Some(size.y),
                    _ => None,
                })
                .expect("window measured from both 2FA cards");
            let hover = egui::Event::PointerMoved(egui::pos2(width - 12.0, fitted * 0.6));
            let _ = render(fitted, vec![hover]);
            let full = render(fitted, vec![]);
            let top = notification_y(&full);
            assert!(
                !scrollbar(&full),
                "spurious scrollbar on {scale}× at {fitted} pt"
            );

            let shorter = fitted - 48.0;
            let _ = render(shorter, vec![]);
            assert!(scrollbar(&render(shorter, vec![])));
            let _ = render(
                shorter,
                vec![egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Page,
                    delta: egui::vec2(0.0, -1.0),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
            for _ in 0..20 {
                let _ = render(shorter, vec![]);
            }
            assert!(notification_y(&render(shorter, vec![])) < top - 20.0);
        }
    }
}
