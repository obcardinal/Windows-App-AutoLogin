//! Link the user's choice to a saved desktop when possible. An open session
//! can also be focused by title when it has no matching catalog entry.
use super::device_launch::{
    open_saved_device, reconnect_window_device, saved_devices, SavedDevice,
};
use super::device_windows::{focus_open_session, open_session_titles};
use super::{device_windows, locked_session, AxElement, AX_ROLE, AX_TITLE, AX_WINDOWS};
use crate::models::{canonical_remote_pc, Account};
use anyhow::{ensure, Context, Result};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const WINDOW_ONLY: &str = "open-window";

#[derive(Clone)]
pub(crate) struct DeviceChoice {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) owner: String,
    pub(crate) remote_pc: Option<String>,
    pub(crate) ambiguous: bool,
}

impl DeviceChoice {
    fn saved(device: &SavedDevice) -> Self {
        Self {
            id: device.id.clone(),
            name: device.name.clone(),
            owner: device.owner.clone(),
            remote_pc: device.remote_pc.clone(),
            ambiguous: false,
        }
    }

    pub(crate) fn picker_label(&self, group: &[DeviceChoice]) -> String {
        if self.ambiguous {
            return format!("{} (multiple windows)", self.name);
        }
        if group
            .iter()
            .any(|other| other.id != self.id && other.name == self.name)
        {
            let owner = if self.owner.is_empty() {
                "Local PC"
            } else {
                &self.owner
            };
            return format!("{} · {owner}", self.name);
        }
        self.name.clone()
    }
}

#[derive(Clone, Default)]
pub(crate) struct DeviceChoices {
    pub(crate) open: Vec<DeviceChoice>,
    pub(crate) saved: Vec<DeviceChoice>,
    pub(crate) notices: Vec<&'static str>,
}

pub(crate) fn device_choices() -> Result<DeviceChoices> {
    // Discovery is passive. Either source can still populate the picker when
    // the other is unavailable (for example, a closed Connection Center).
    choices_from_sources(open_session_titles(), saved_devices())
}

fn choices_from_sources(
    sessions: Result<Vec<String>>,
    catalog: Result<Vec<SavedDevice>>,
) -> Result<DeviceChoices> {
    ensure!(
        sessions.is_ok() || catalog.is_ok(),
        "Could not read open windows or saved desktops. Check Accessibility access for AutoLogin and refresh."
    );
    let mut choices = DeviceChoices::default();
    if sessions.is_err() {
        choices
            .notices
            .push("Open windows could not be read. Check Accessibility access for AutoLogin.");
    }
    if catalog.is_err() {
        choices.notices.push("Couldn’t load saved desktops.");
    }
    let mut windows = BTreeMap::new();
    for name in sessions.unwrap_or_default() {
        *windows.entry(name).or_insert(0usize) += 1;
    }
    let catalog = catalog.unwrap_or_default();
    for (name, count) in &windows {
        let mut matches = catalog.iter().filter(|d| &d.name == name);
        let choice = match (matches.next(), matches.next()) {
            (Some(device), None) if *count == 1 => DeviceChoice::saved(device),
            _ => DeviceChoice {
                id: WINDOW_ONLY.into(),
                name: name.clone(),
                owner: String::new(),
                remote_pc: None,
                ambiguous: *count > 1,
            },
        };
        choices.open.push(choice);
    }
    for device in &catalog {
        if !choices.open.iter().any(|choice| choice.id == device.id) {
            choices.saved.push(DeviceChoice::saved(device));
        }
    }
    choices
        .saved
        .sort_by(|a, b| (&a.name, &a.owner).cmp(&(&b.name, &b.owner)));
    Ok(choices)
}

pub(crate) struct LaunchHost {
    address: String,
    allow_short_name: bool,
}

impl LaunchHost {
    pub(crate) fn for_account(account: &Account, accounts: &[Account]) -> Option<Self> {
        let address = canonical_remote_pc(&account.remote_pc)?;
        if crate::remote_pc::is_cloud_pc_gateway(&address) {
            return None;
        }
        let label = address.split('.').next()?;
        let allow_short_name = address.parse::<std::net::IpAddr>().is_err()
            && !accounts.iter().any(|other| {
                other.id != account.id
                    && canonical_remote_pc(&other.remote_pc)
                        .is_some_and(|host| host.split('.').next() == Some(label))
            });
        Some(Self {
            address,
            allow_short_name,
        })
    }

    /// Windows App can show the Windows computer name without its DNS suffix.
    /// This comparison only chooses a card to open in the current profile.
    pub(super) fn matches(&self, device_name: &str) -> bool {
        let Some(name) = canonical_remote_pc(device_name) else {
            return false;
        };
        name == self.address
            || (self.allow_short_name
                && !name.contains('.')
                && self
                    .address
                    .split_once('.')
                    .is_some_and(|(label, _)| label == name))
    }
}

pub(crate) struct DesktopLaunch {
    account: Account,
    host: Option<LaunchHost>,
    other_titles: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EnterOutcome {
    Focused,
    ConnectRequested,
}

impl EnterOutcome {
    fn should_prepare_iphone(self, account: &Account) -> bool {
        self == Self::ConnectRequested && account.enabled && account.iphone_authenticator_enabled
    }
}

impl DesktopLaunch {
    pub(crate) fn for_account(account: &Account, accounts: &[Account]) -> Self {
        Self {
            account: account.clone(),
            host: LaunchHost::for_account(account, accounts),
            other_titles: accounts
                .iter()
                .filter(|other| other.id != account.id && !other.vm_target.is_empty())
                .map(|other| other.vm_target.clone())
                .collect(),
        }
    }

    pub(crate) fn open(&self) -> Result<()> {
        if self.open_and_check_preparation()? {
            // The full UI requests preparation from the resident supervisor.
            let _ = std::thread::Builder::new()
                .name("iphone-wifi-request".into())
                .spawn(crate::single_instance::request_iphone_wifi_preparation);
        }
        Ok(())
    }

    pub(crate) fn open_and_check_preparation(&self) -> Result<bool> {
        self.open_with_lock(crate::single_instance::acquire_desktop_launch_lock()?)
    }

    pub(crate) fn open_with_lock(&self, _launch_lock: std::fs::File) -> Result<bool> {
        let account = &self.account;
        let capture = EnterWindowCapture::for_account(account);
        let focus = |title: &str| {
            let focused = self.focus_if_unshared(title, focus_open_session)?;
            if focused {
                if let (Some(capture), Ok(Some(app))) = (&capture, device_windows::running_app()) {
                    capture.focused(&app, title);
                }
            }
            Ok(focused)
        };
        let outcome = open_with(
            account,
            saved_devices,
            focus,
            |device, shared_in_catalog| {
                open_saved_device(
                    device,
                    shared_in_catalog || !self.unshared_title(&device.name),
                    capture.as_ref(),
                )
            },
            |title| {
                if self.host.is_none() && self.unshared_title(title) {
                    if let Ok(devices) = saved_devices() {
                        if let Some(device) =
                            saved_window_device(&devices, title, &account.username)?
                        {
                            return open_saved_device(
                                device,
                                !has_unique_title(&devices, device),
                                capture.as_ref(),
                            );
                        }
                    }
                }
                reconnect_window_device(
                    title,
                    &account.username,
                    self.host.as_ref(),
                    |candidate| self.unshared_title(candidate),
                    capture.as_ref(),
                )
            },
        )?;
        Ok(outcome.should_prepare_iphone(account))
    }

    fn unshared_title(&self, title: &str) -> bool {
        !self.other_titles.iter().any(|other| other == title)
    }

    fn focus_if_unshared(
        &self,
        title: &str,
        focus: impl FnOnce(&str) -> Result<bool>,
    ) -> Result<bool> {
        // The Window menu has no account identity. Even one open window can
        // belong to another account when both profiles use the same title.
        if self.unshared_title(title) {
            focus(title)
        } else {
            Ok(false)
        }
    }
}

// Stop obsolete observations in this process. The supervisor also checks a
// shared capture token so Enter in the UI cancels a pending shortcut launch.
static ENTER_WINDOW_GENERATION: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy)]
pub(super) struct EnterWindowCapture {
    token: uuid::Uuid,
    account_id: uuid::Uuid,
    generation: u64,
}

pub(super) struct PendingEnterWindow {
    capture: EnterWindowCapture,
    pid: i32,
    title: String,
    previous: Vec<u32>,
    notifications: Option<crate::background::window_hints::WindowObservation>,
}

impl EnterWindowCapture {
    fn for_account(account: &Account) -> Option<Self> {
        let generation = ENTER_WINDOW_GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
        let token = uuid::Uuid::new_v4();
        // Also cancel a previous capture when this account's option is off.
        // Failure disables only this optional capture, never the desktop launch.
        if let Err(error) = crate::single_instance::request_begin_vm_window_capture(token) {
            tracing::debug!(%error, "Could not begin retaining the Enter window association");
            return None;
        }
        account.vm_mouse_movement_enabled().then_some(())?;
        Some(Self {
            token,
            account_id: uuid::Uuid::parse_str(&account.id).ok()?,
            generation,
        })
    }

    pub(super) fn focused(&self, app: &AxElement, title: &str) {
        let Some(window) = device_windows::focused_session(app, title) else {
            return;
        };
        let Some(id) = locked_session::window_id(&window) else {
            return;
        };
        let Some(pid) = app.process_id() else {
            return;
        };
        if !session_window_ids(app, title, &[]).is_ok_and(|ids| ids == [id]) {
            return;
        }
        let capture = *self;
        // IPC waits for the supervisor's acknowledgement on its own thread.
        let _ = std::thread::Builder::new()
            .name("remember-enter-window".into())
            .spawn(move || capture.remember(pid, id));
    }

    pub(super) fn before_connect(
        &self,
        app: &AxElement,
        title: &str,
    ) -> Option<PendingEnterWindow> {
        let pid = app.process_id()?;
        // Retain creation notifications before issuing Connect. The snapshot
        // below still has to prove which matching windows already existed.
        let notifications = crate::background::window_hints::observe_connection_windows(
            pid,
            std::thread::current(),
        );
        Some(PendingEnterWindow {
            capture: *self,
            pid,
            title: title.to_owned(),
            previous: session_window_ids(app, title, &[]).ok()?,
            notifications,
        })
    }

    fn current(&self) -> bool {
        self.generation == ENTER_WINDOW_GENERATION.load(Ordering::Relaxed)
    }

    fn remember(&self, pid: i32, id: u32) {
        if self.current() {
            if let Err(error) = crate::single_instance::request_remember_vm_window(
                self.token,
                self.account_id,
                pid,
                id,
            ) {
                tracing::debug!(%error, "Could not retain the Enter window association");
            }
        }
    }
}

impl PendingEnterWindow {
    pub(super) fn start(self) {
        let _ = std::thread::Builder::new()
            .name("observe-enter-window".into())
            .spawn(move || {
                let Some(app) = AxElement::application(self.pid) else {
                    return;
                };
                let deadline = Instant::now() + Duration::from_secs(180);
                let mut notified_windows: Vec<AxElement> = Vec::new();
                while self.capture.current() && Instant::now() < deadline {
                    // An AX notification retains the native window while it
                    // moves to another Space and disappears from AXWindows.
                    notified_windows.retain(|window| {
                        window.process_id() == Some(self.pid)
                            && window.string_attr(AX_ROLE).as_deref() == Some("AXWindow")
                    });
                    if let Some(observer) = &self.notifications {
                        for element in std::iter::from_fn(|| observer.take_window()) {
                            let Some(window) = AxElement::from_cf(&element).filter(|window| {
                                window.process_id() == Some(self.pid)
                                    && window.string_attr(AX_ROLE).as_deref() == Some("AXWindow")
                            }) else {
                                continue;
                            };
                            if !notified_windows
                                .iter()
                                .any(|known| known.same_element(&window))
                            {
                                if notified_windows.len() == 32 {
                                    notified_windows.remove(0);
                                }
                                notified_windows.push(window);
                            }
                        }
                    }
                    // Session menu items and AXWindows can arrive on different
                    // notifications while authentication or Spaces are changing.
                    let current = session_window_ids(&app, &self.title, &notified_windows)
                        .unwrap_or_default();
                    if let Some(id) = newly_connected_window(&self.previous, &current) {
                        // Check the original process before publishing its window number.
                        if device_windows::running_app().is_ok_and(|current| {
                            current.is_some_and(|app| app.process_id() == Some(self.pid))
                        }) {
                            self.capture.remember(self.pid, id);
                        }
                        return;
                    }
                    std::thread::park_timeout(Duration::from_millis(500));
                }
            });
    }
}

fn newly_connected_window(previous: &[u32], current: &[u32]) -> Option<u32> {
    let [id] = current else {
        return None;
    };
    (!previous.contains(id)).then_some(*id)
}

fn session_window_ids(app: &AxElement, title: &str, notified: &[AxElement]) -> Result<Vec<u32>> {
    let entries = device_windows::session_entries(app)?;
    if device_windows::exact_session(&entries, title)?.is_none() {
        return Ok(Vec::new());
    }
    let mut windows = app.array_attr_checked(AX_WINDOWS).unwrap_or_default();
    windows.extend(notified.iter().cloned());
    if let Some(focused) = app.element_attr("AXFocusedWindow") {
        if !windows.iter().any(|window| window.same_element(&focused)) {
            windows.push(focused);
        }
    }
    let mut ids = Vec::new();
    for window in windows {
        if window.process_id() == app.process_id()
            && window.string_attr(AX_ROLE).as_deref() == Some("AXWindow")
            && window.string_attr(AX_TITLE).as_deref() == Some(title)
        {
            let id = locked_session::window_id(&window)
                .context("The desktop window number is unavailable.")?;
            ids.push(id);
        }
    }
    ids.sort_unstable();
    ids.dedup();
    ensure!(
        ids.len() == 1,
        "The connected desktop window is not uniquely observable."
    );
    Ok(ids)
}

pub(crate) fn remote_pc_session_title(id: &str, name: &str, owner: &str) -> Result<Option<String>> {
    session_title_with(id, name, owner, saved_devices)
}

fn session_title_with(
    id: &str,
    name: &str,
    owner: &str,
    catalog: impl FnOnce() -> Result<Vec<SavedDevice>>,
) -> Result<Option<String>> {
    if id.is_empty() && name.is_empty() && owner.is_empty() {
        return Ok(None);
    }
    if id == WINDOW_ONLY {
        ensure!(!name.trim().is_empty(), "Choose a connected desktop.");
        return Ok(Some(name.to_owned()));
    }
    let catalog = catalog()?;
    let device = selected_saved_device(&catalog, id, name, owner)?;
    ensure!(
        has_unique_title(&catalog, device),
        "Several saved desktops have this name. Choose the connected window in the device picker and try again."
    );
    Ok(Some(device.name.clone()))
}

fn open_with(
    account: &Account,
    catalog: impl FnOnce() -> Result<Vec<SavedDevice>>,
    focus: impl FnOnce(&str) -> Result<bool>,
    connect: impl FnOnce(&SavedDevice, bool) -> Result<EnterOutcome>,
    reconnect: impl FnOnce(&str) -> Result<EnterOutcome>,
) -> Result<EnterOutcome> {
    let name = account.vm_target.as_str();
    if account.vm_device_id == WINDOW_ONLY {
        ensure!(!name.trim().is_empty(), "The linked VM has no device name.");
        return if focus(name)? {
            Ok(EnterOutcome::Focused)
        } else {
            reconnect(name)
        };
    }

    let catalog = catalog()?;
    let device = selected_saved_device(&catalog, &account.vm_device_id, name, &account.vm_profile)?;
    if device.id.starts_with("workspace:") {
        let expected_owner = if account.vm_profile.trim().is_empty() {
            &account.username
        } else {
            &account.vm_profile
        };
        ensure!(
            !device.owner.trim().is_empty()
                && super::usernames_match(expected_owner, &device.owner),
            "This Windows App desktop belongs to another profile. Choose the desktop for this account."
        );
    }
    let unique_title = has_unique_title(&catalog, device);
    if unique_title && focus(&device.name)? {
        return Ok(EnterOutcome::Focused);
    }
    connect(device, !unique_title)
}

// Windows App identifies its session windows by title only.
fn has_unique_title(catalog: &[SavedDevice], device: &SavedDevice) -> bool {
    catalog.iter().filter(|d| d.name == device.name).count() == 1
}

fn saved_window_device<'a>(
    devices: &'a [SavedDevice],
    title: &str,
    account_email: &str,
) -> Result<Option<&'a SavedDevice>> {
    let mut matches = devices.iter().filter(|device| {
        device.name == title
            && (device.id.starts_with("bookmark:")
                || (!device.owner.is_empty()
                    && device.owner.eq_ignore_ascii_case(account_email.trim())))
    });
    let device = matches.next();
    ensure!(matches.next().is_none(), "More than one saved desktop matches this VM. Choose the intended device in the account editor.");
    Ok(device)
}

fn selected_saved_device<'a>(
    catalog: &'a [SavedDevice],
    id: &str,
    name: &str,
    owner: &str,
) -> Result<&'a SavedDevice> {
    let mut matches = catalog.iter().filter(|device| {
        if id.is_empty() {
            // Bindings saved by previous versions used a device name and a profile email.
            device.name == name && !owner.is_empty() && device.owner.eq_ignore_ascii_case(owner)
        } else {
            device.id == id
        }
    });
    let device = matches.next().context(
        "This desktop is no longer in Windows App. Choose the device again in the account editor.",
    )?;
    ensure!(matches.next().is_none(), "More than one saved desktop matches this link. Choose the device again in the account editor.");
    Ok(device)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enter_capture_accepts_only_one_new_native_window() {
        assert_eq!(newly_connected_window(&[], &[7]), Some(7));
        assert_eq!(newly_connected_window(&[4], &[7]), Some(7));
        assert_eq!(newly_connected_window(&[7], &[7]), None);
        assert_eq!(newly_connected_window(&[], &[]), None);
        assert_eq!(newly_connected_window(&[4], &[4, 7]), None);
        assert_eq!(newly_connected_window(&[], &[7, 8]), None);
    }

    fn saved() -> SavedDevice {
        SavedDevice::for_test("workspace:example", "Desktop", "owner@example.test")
    }

    #[test]
    fn unbound_and_window_only_imports_do_not_require_a_catalog() {
        let no_catalog = || panic!("an explicit window or unbound account needs no catalog");
        assert_eq!(session_title_with("", "", "", no_catalog).unwrap(), None);
        assert_eq!(
            session_title_with(WINDOW_ONLY, "Visible", "", no_catalog)
                .unwrap()
                .as_deref(),
            Some("Visible")
        );
        assert!(session_title_with(WINDOW_ONLY, "", "", no_catalog).is_err());
    }

    #[test]
    fn import_resolves_current_catalog_title_and_rejects_stale_or_ambiguous_bindings() {
        for (id, name, owner) in [
            ("workspace:example", "Before rename", ""),
            ("", "Desktop", "OWNER@example.test"),
        ] {
            assert_eq!(
                session_title_with(id, name, owner, || Ok(vec![saved()]))
                    .unwrap()
                    .as_deref(),
                Some("Desktop")
            );
        }
        assert!(
            session_title_with("workspace:removed", "Desktop", "", || Ok(vec![saved()])).is_err()
        );
        assert!(session_title_with("", "Desktop", "", || Ok(vec![saved()])).is_err());
        assert!(session_title_with("", "", "owner@example.test", || Ok(vec![saved()])).is_err());
        let other = SavedDevice::for_test("workspace:other", "Desktop", "other@example.test");
        assert!(
            session_title_with("workspace:example", "Desktop", "", || Ok(vec![
                saved(),
                other
            ]))
            .is_err()
        );
        assert!(
            session_title_with("workspace:example", "Desktop", "", || Ok(vec![
                saved(),
                saved()
            ]))
            .is_err()
        );
    }

    #[test]
    fn live_choice_keeps_its_saved_id_for_reconnect_and_is_listed_once() {
        let choices = choices_from_sources(Ok(vec!["Desktop".into()]), Ok(vec![saved()])).unwrap();
        assert_eq!(choices.open[0].id, saved().id);
        assert!(choices.saved.is_empty());
        assert!(choices.notices.is_empty());

        let other = SavedDevice::for_test("workspace:another", "Desktop", "other@example.test");
        let choices =
            choices_from_sources(Ok(vec!["Desktop".into()]), Ok(vec![saved(), other])).unwrap();
        assert_eq!(choices.open[0].id, WINDOW_ONLY);
        assert_eq!(choices.saved.len(), 2);
    }

    #[test]
    fn picker_disambiguates_only_byte_identical_names_in_the_same_group() {
        let choice = |name, owner, id| DeviceChoice::saved(&SavedDevice::for_test(id, name, owner));
        let work = choice("Caf\u{e9}", "Work", "workspace:1");
        let accent = choice("Cafe\u{301}", "Work", "workspace:2");
        let local = choice("Caf\u{e9}", "", "bookmark:3");
        let group = [work.clone(), accent.clone()];
        assert_eq!(work.picker_label(&group), work.name);
        assert_eq!(accent.picker_label(&group), accent.name);
        let group = [work.clone(), accent.clone(), local.clone()];
        assert_eq!(work.picker_label(&group), "Caf\u{e9} · Work");
        assert_eq!(local.picker_label(&group), "Caf\u{e9} · Local PC");
        assert_eq!(accent.picker_label(&group), accent.name);
        let ambiguous = DeviceChoice {
            ambiguous: true,
            ..work
        };
        assert_eq!(
            ambiguous.picker_label(&group),
            "Caf\u{e9} (multiple windows)"
        );
    }

    #[test]
    fn picker_exposes_the_bookmark_host_only_for_the_matching_device() {
        let mut bookmark = SavedDevice::for_test("bookmark:pc", "Office PC", "");
        bookmark.remote_pc = Some("office.example".into());
        let closed = choices_from_sources(Ok(vec![]), Ok(vec![bookmark.clone()])).unwrap();
        assert_eq!(closed.saved[0].remote_pc.as_deref(), Some("office.example"));

        let open = choices_from_sources(Ok(vec!["Office PC".into()]), Ok(vec![bookmark.clone()]))
            .unwrap();
        assert_eq!(open.open[0].remote_pc.as_deref(), Some("office.example"));
        assert!(open.saved.is_empty());

        let other = SavedDevice::for_test("workspace:other", "Office PC", "other@example.test");
        let ambiguous = choices_from_sources(Ok(vec!["Office PC".into()]), Ok(vec![bookmark, other]))
            .unwrap();
        assert_eq!(ambiguous.open[0].id, WINDOW_ONLY);
        assert!(ambiguous.open[0].remote_pc.is_none());
    }

    #[test]
    fn failure_of_one_source_does_not_hide_the_other() {
        let choices = choices_from_sources(
            Ok(vec!["Open remote desktop".into()]),
            Err(anyhow::anyhow!("unavailable")),
        )
        .unwrap();
        assert_eq!(choices.open[0].id, WINDOW_ONLY);
        assert_eq!(choices.notices.len(), 1);
        let choices =
            choices_from_sources(Err(anyhow::anyhow!("unavailable")), Ok(vec![saved()])).unwrap();
        assert_eq!(choices.saved[0].id, saved().id);
        let duplicates = choices_from_sources(Ok(vec!["Shared".into(); 2]), Ok(vec![])).unwrap();
        assert!(duplicates.open[0].ambiguous);
    }

    fn linked(id: &str, title: &str, owner: &str) -> Account {
        let mut account = Account::new("owner@example.test");
        account.vm_device_id = id.into();
        account.vm_target = title.into();
        account.vm_profile = owner.into();
        account
    }

    #[test]
    fn existing_link_focuses_first_and_connects_only_if_the_session_is_closed() {
        // A previous version saved only the name and account UPN. A new link
        // can also survive a rename because it identifies the catalog record.
        for (id, name, owner) in [
            ("", "Desktop", "OWNER@example.test"),
            ("workspace:example", "Old name", ""),
        ] {
            let outcome = open_with(
                &linked(id, name, owner),
                || Ok(vec![saved()]),
                |title| {
                    assert_eq!(title, "Desktop");
                    Ok(true)
                },
                |_, _| panic!("an open session must not reconnect"),
                |_| panic!("saved catalog binding"),
            )
            .unwrap();
            assert_eq!(outcome, EnterOutcome::Focused);
        }
        let outcome = open_with(
            &linked("workspace:example", "Desktop", ""),
            || Ok(vec![saved()]),
            |_| Ok(false),
            |d, shared| {
                assert!(!shared);
                assert_eq!(d.id, saved().id);
                Ok(EnterOutcome::ConnectRequested)
            },
            |_| panic!("saved catalog binding"),
        )
        .unwrap();
        assert_eq!(outcome, EnterOutcome::ConnectRequested);
        let outcome = open_with(
            &linked(WINDOW_ONLY, "Visible", ""),
            || panic!("no catalog needed"),
            |_| Ok(true),
            |_, _| panic!("focus only"),
            |_| panic!("an open window must not start another connection"),
        )
        .unwrap();
        assert_eq!(outcome, EnterOutcome::Focused);
        assert!(open_with(
            &linked("", "Desktop", "different@example.test"),
            || Ok(vec![saved()]),
            |_| panic!("wrong profile"),
            |_, _| panic!("wrong profile"),
            |_| panic!("wrong profile"),
        )
        .is_err());
    }

    #[test]
    fn shared_titles_use_the_requested_profile_even_with_only_one_open_session() {
        let mut selected = Account::new("one@example.test");
        selected.vm_device_id = WINDOW_ONLY.into();
        selected.vm_target = "Desktop".into();
        let mut other = Account::new("two@example.test");
        other.vm_target = "Desktop".into();
        other.enabled = false; // Its VM can stay open after monitoring is disabled.
        let launch = DesktopLaunch::for_account(&selected, &[selected.clone(), other]);
        let focus = |title: &str| {
            launch.focus_if_unshared(title, |_| {
                panic!("title alone cannot identify this account")
            })
        };
        let outcome = open_with(
            &linked(WINDOW_ONLY, "Desktop", ""),
            || panic!("no catalog is required"),
            focus,
            |_, _| panic!("a window link needs the profile"),
            |title| {
                assert_eq!(title, "Desktop");
                Ok(EnterOutcome::Focused)
            },
        )
        .unwrap();
        assert_eq!(outcome, EnterOutcome::Focused);
        // A saved device may acquire a title claimed by another account.
        let outcome = open_with(
            &linked("workspace:example", "Previous name", ""),
            || Ok(vec![saved()]),
            focus,
            |device, _| {
                assert_eq!(device.id, "workspace:example");
                Ok(EnterOutcome::ConnectRequested)
            },
            |_| panic!("a catalog link must connect its selected record"),
        )
        .unwrap();
        assert_eq!(outcome, EnterOutcome::ConnectRequested);
        assert!(launch.focus_if_unshared("Unique VM", |_| Ok(true)).unwrap());
    }

    #[test]
    fn closed_window_link_reconnects_the_selected_vm_without_reopening_the_editor() {
        let mut requested = Vec::new();
        open_with(
            &linked(WINDOW_ONLY, "Selected VM", ""),
            || panic!("a window binding is independent of the saved catalog ID"),
            |name| {
                assert_eq!(name, "Selected VM");
                Ok(false)
            },
            |_, _| panic!("a window binding has no saved ID"),
            |name| {
                requested.push(name.to_owned());
                Ok(EnterOutcome::ConnectRequested)
            },
        )
        .unwrap();
        assert_eq!(requested, ["Selected VM"]);
        assert!(open_with(
            &linked(WINDOW_ONLY, "Selected VM", ""),
            || panic!("no catalog ID"),
            |_| anyhow::bail!("ambiguous open windows"),
            |_, _| panic!("ambiguous"),
            |_| panic!("an ambiguous open session must not reconnect"),
        )
        .is_err());
    }

    #[test]
    fn saved_workspace_checks_owner_before_focusing_or_opening_a_session() {
        let mut account = linked("workspace:example", "Desktop", "OWNER@example.test");
        account.username = "rdp-user@example.test".into();
        open_with(
            &account,
            || Ok(vec![saved()]),
            |_| Ok(true),
            |_, _| panic!("already focused in explicitly bound workspace"),
            |_| panic!("workspace has a verified catalog ID"),
        )
        .unwrap();
        for (username, profile) in [
            ("other@example.test", ""),
            ("owner@example.test", "other@example.test"),
        ] {
            account.username = username.into();
            account.vm_profile = profile.into();
            assert!(open_with(
                &account,
                || Ok(vec![saved()]),
                |_| panic!("workspace owned by another profile"),
                |_, _| panic!("workspace owned by another profile"),
                |_| panic!("workspace owned by another profile"),
            )
            .is_err());
        }
        account.vm_profile.clear();
        open_with(
            &account,
            || {
                Ok(vec![
                    saved(),
                    SavedDevice::for_test("workspace:other", "Desktop", "other@example.test"),
                ])
            },
            |_| panic!("duplicate workspace name"),
            |device, shared| {
                assert!(shared);
                assert_eq!(device.id, "workspace:example");
                Ok(EnterOutcome::ConnectRequested)
            },
            |_| panic!("workspace has a verified catalog ID"),
        )
        .unwrap();
    }

    #[test]
    fn enter_requests_iphone_preparation_only_for_an_enabled_opted_in_new_connection() {
        let mut account = Account::new("owner@example.test");
        for (enabled, opted_in) in [(true, true), (true, false), (false, true), (false, false)] {
            account.enabled = enabled;
            account.iphone_authenticator_enabled = opted_in;
            assert!(!EnterOutcome::Focused.should_prepare_iphone(&account));
            assert_eq!(
                EnterOutcome::ConnectRequested.should_prepare_iphone(&account),
                enabled && opted_in
            );
        }
    }

    #[test]
    fn resolves_a_closed_window_by_exact_title_and_account() {
        let other = SavedDevice::for_test("workspace:other", "Desktop", "other@example.test");
        let mut devices = vec![other, saved()];
        assert_eq!(
            saved_window_device(&devices, "Desktop", "OWNER@example.test").unwrap(),
            Some(&devices[1])
        );
        assert!(saved_window_device(&devices, "Desk", "owner@example.test")
            .unwrap()
            .is_none());
        assert!(
            saved_window_device(&devices, "Desktop", "unrelated@example.test")
                .unwrap()
                .is_none()
        );
        devices.push(SavedDevice::for_test("bookmark:pc", "Desktop", ""));
        assert!(saved_window_device(&devices, "Desktop", "owner@example.test").is_err());
    }
}
