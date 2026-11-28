//! Account authentication choices and details for the iPhone shared by this Mac.
use crate::iphone_setup_info::{self, HelperFiles, PairedPhone, SetupInfo};
use crate::ui::theme;
use eframe::egui;
use std::sync::{Arc, OnceLock};

#[derive(Clone, Default)]
struct DeviceSnapshot(Arc<OnceLock<SetupInfo>>);

pub(super) fn start_task<T: Send + Sync + 'static>(
    ctx: &egui::Context,
    work: impl FnOnce() -> T + Send + 'static,
    unavailable: T,
) -> Arc<OnceLock<T>> {
    let result = Arc::new(OnceLock::new());
    start_task_into(ctx, &result, work, unavailable);
    result
}

fn start_task_into<T: Send + Sync + 'static>(
    ctx: &egui::Context,
    result: &Arc<OnceLock<T>>,
    work: impl FnOnce() -> T + Send + 'static,
    unavailable: T,
) {
    let completion = Arc::clone(result);
    let repaint = ctx.clone();
    let viewport = ctx.viewport_id();
    if std::thread::Builder::new()
        .name("iphone-settings".into())
        .spawn(move || {
            let _ = completion.set(work());
            repaint.request_repaint_of(viewport);
        })
        .is_err()
    {
        let _ = result.set(unavailable);
    }
}

impl DeviceSnapshot {
    fn get(ctx: &egui::Context) -> Self {
        let id = egui::Id::new("iphone_setup_info");
        let (snapshot, fresh) = ctx.data_mut(|data| {
            if let Some(cached) = data.get_temp::<Self>(id) {
                return (cached, false);
            }
            let snapshot = Self::default();
            data.insert_temp(id, snapshot.clone());
            (snapshot, true)
        });
        if fresh {
            start_task_into(
                ctx,
                &snapshot.0,
                iphone_setup_info::read,
                SetupInfo::ConfigUnavailable,
            );
        }
        snapshot
    }

    fn invalidate(ctx: &egui::Context) {
        ctx.data_mut(|data| data.remove::<Self>(egui::Id::new("iphone_setup_info")));
    }
}

fn details_id() -> egui::Id {
    egui::Id::new("iphone_sign_in_details")
}

#[derive(Clone, Copy, Hash, PartialEq)]
enum PhonePage {
    Details,
    Setup,
    Helper,
}

pub(super) fn refresh_device_info(ctx: &egui::Context) {
    DeviceSnapshot::invalidate(ctx);
}

#[cfg(test)]
pub(super) fn set_connected_phone_for_test(ctx: &egui::Context) {
    let snapshot = DeviceSnapshot(Arc::new(OnceLock::from(SetupInfo::Selected {
        id: "test".into(),
        name: Some("Test iPhone".into()),
        wifi_connected: true,
        helper_files: HelperFiles::Current,
    })));
    ctx.data_mut(|data| data.insert_temp(egui::Id::new("iphone_setup_info"), snapshot));
}

pub(crate) fn close_details(ctx: &egui::Context) {
    crate::ui::iphone_setup_guide::cancel(ctx);
    ctx.data_mut(|data| {
        data.remove::<PhonePage>(details_id());
        if let Some(mut form) = data.get_temp::<PhoneForm>(details_id()) {
            // Let an in-flight Wi-Fi check finish before accepting a new choice,
            // but don't start setup for a connection page the user has left.
            if form
                .connect
                .as_ref()
                .is_some_and(|task| task.get().is_none())
            {
                form.draft = None;
                data.insert_temp(details_id(), form);
            } else {
                data.remove::<PhoneForm>(details_id());
            }
        }
    });
}

/// Keep the UI process alive until helper cancellation and any selected-phone write finish.
pub(crate) fn exit_work_pending(ctx: &egui::Context) -> bool {
    crate::ui::iphone_setup_guide::busy(ctx)
        || ctx.data(|data| {
            data.get_temp::<PhoneForm>(details_id())
                .and_then(|form| form.connect)
                .is_some_and(|work| work.get().is_none())
        })
}

fn open_page(ctx: &egui::Context, page: PhonePage) {
    if page == PhonePage::Helper {
        crate::ui::iphone_setup_guide::refresh(ctx);
    }
    ctx.data_mut(|data| {
        if page == PhonePage::Setup
            && !data
                .get_temp::<PhoneForm>(details_id())
                .is_some_and(|form| form.connect.is_some())
        {
            data.remove::<PhoneForm>(details_id());
        }
        data.insert_temp(details_id(), page);
    });
    ctx.request_repaint();
}

fn device_label(info: Option<&SetupInfo>) -> &str {
    match info {
        None => "Checking…",
        Some(SetupInfo::NotConfigured | SetupInfo::NoDeviceSelected) => "No iPhone selected",
        Some(SetupInfo::ConfigUnavailable) => "Setup information unavailable",
        Some(SetupInfo::Selected { name, .. }) => name.as_deref().unwrap_or("Selected iPhone"),
    }
}

struct DevicePresentation<'a> {
    title: &'a str,
    caption: &'static str,
    action: &'static str,
    page: PhonePage,
}

fn device_presentation(info: Option<&SetupInfo>) -> DevicePresentation<'_> {
    let (caption, page, action) = match info {
        Some(SetupInfo::NotConfigured | SetupInfo::NoDeviceSelected) => (
            "Connect over Wi-Fi with Xcode",
            PhonePage::Setup,
            "Connect iPhone…",
        ),
        Some(SetupInfo::Selected {
            helper_files: HelperFiles::NotInstalled | HelperFiles::NeedsSetup,
            ..
        }) => (
            "Connect to prepare iPhone sign-in",
            PhonePage::Setup,
            "Connect iPhone…",
        ),
        Some(SetupInfo::Selected {
            wifi_connected: true,
            ..
        }) => (
            "Connected over Wi-Fi",
            PhonePage::Details,
            "Sign-in details…",
        ),
        Some(SetupInfo::Selected {
            wifi_connected: false,
            ..
        }) => ("Wi-Fi disconnected", PhonePage::Details, "Sign-in details…"),
        _ => ("iPhone connection", PhonePage::Setup, "Connect iPhone…"),
    };
    DevicePresentation {
        title: device_label(info),
        caption,
        page,
        action,
    }
}

pub(super) fn summary(ui: &mut egui::Ui) {
    let snapshot = DeviceSnapshot::get(ui.ctx());
    let DevicePresentation {
        title,
        caption,
        page,
        action,
    } = device_presentation(snapshot.0.get());
    let text_height = ui.text_style_height(&egui::TextStyle::Body)
        + ui.text_style_height(&egui::TextStyle::Small)
        + 3.0;
    let (_, details) = egui::containers::Sides::new()
        .height(text_height.max(ui.spacing().interact_size.y))
        .shrink_left()
        .show(
            ui,
            |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.add(egui::Label::new(egui::RichText::new(title).strong()).truncate())
                        .on_hover_text(title);
                    ui.label(egui::RichText::new(caption).small().color(theme::MUTED));
                });
            },
            |ui| theme::settings_button(ui, action),
        );
    if details.clicked() {
        open_page(ui.ctx(), page);
    }
}

pub(crate) fn show_if_open(ui: &mut egui::Ui) -> Option<f32> {
    let page = ui
        .ctx()
        .data(|data| data.get_temp::<PhonePage>(details_id()))?;
    if ui.input(|input| input.viewport().close_requested()) {
        close_details(ui.ctx());
        return None;
    }
    let top = ui.cursor().top();
    let (_, back) = egui::containers::Sides::new()
        .height(36.0)
        .shrink_left()
        .show(
            ui,
            |ui| {
                ui.heading(match page {
                    PhonePage::Setup => "iPhone connection",
                    PhonePage::Details => "iPhone sign-in",
                    PhonePage::Helper => "Set up iPhone automation",
                })
            },
            |ui| {
                ui.add_enabled(
                    !crate::ui::iphone_setup_guide::busy(ui.ctx()),
                    theme::secondary_button(if page == PhonePage::Helper {
                        "Back"
                    } else {
                        "Back to Settings"
                    }),
                )
            },
        );
    if back.clicked()
        || (!crate::ui::iphone_setup_guide::busy(ui.ctx())
            && !egui::Popup::is_any_open(ui.ctx())
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)))
    {
        if page == PhonePage::Helper {
            open_page(ui.ctx(), PhonePage::Details);
        } else {
            close_details(ui.ctx());
        }
        ui.ctx().request_repaint();
        return Some(ui.cursor().top() - top);
    }

    let body = egui::ScrollArea::vertical()
        .id_salt(("iphone_sign_in_scroll", page))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            if page == PhonePage::Setup {
                show_setup(ui);
                return;
            }
            if page == PhonePage::Helper {
                crate::ui::iphone_setup_guide::show(ui);
                return;
            }
            super::settings::section(ui, "SHARED IPHONE", show_shared_phone);
            ui.add_space(12.0);
            super::settings::section(ui, "MICROSOFT AUTHENTICATOR", |ui| {
                let snapshot = DeviceSnapshot::get(ui.ctx());
                if let Some(message) = helper_status(snapshot.0.get()) {
                    ui.label(message);
                }
                if ui
                    .add(theme::secondary_button("Set up automation…"))
                    .clicked()
                {
                    open_page(ui.ctx(), PhonePage::Helper);
                }
                ui.add_space(4.0);
                let column_gap = 14.0;
                let description_width = (ui.available_width() - 106.0 - column_gap).max(1.0);
                egui::Grid::new("iphone_sign_in_steps")
                    .num_columns(2)
                    .spacing([column_gap, 8.0])
                    .max_col_width(description_width)
                    .show(ui, |ui| {
                        for (label, description) in SIGN_IN_STEPS {
                            ui.label(egui::RichText::new(label).strong());
                            ui.add(egui::Label::new(description).wrap());
                            ui.end_row();
                        }
                    });
            });
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new("In Accounts, open an account and turn on 2FA → Use iPhone.")
                    .small()
                    .color(theme::MUTED),
            );
        });
    Some(body.inner_rect.top() - top + body.content_size.y)
}

const SIGN_IN_STEPS: [(&str, &str); 3] = [
    (
        "Before sign-in",
        "Unlock your iPhone on the same Wi-Fi as your Mac.",
    ),
    ("On your Mac", "Monitor reads the number in Windows App."),
    (
        "On your iPhone",
        "AutoLogin enters the number in Microsoft Authenticator. Complete Face ID if prompted.",
    ),
];

fn helper_status(info: Option<&SetupInfo>) -> Option<&'static str> {
    match info {
        Some(SetupInfo::Selected {
            helper_files: HelperFiles::NotInstalled,
            ..
        }) => Some("To use this iPhone for sign-in, set up the Mac helper."),
        Some(SetupInfo::Selected {
            helper_files: HelperFiles::NeedsSetup,
            ..
        }) => Some("Run setup again to update or repair the Mac helper."),
        _ => None,
    }
}

fn shared_phone_status(info: Option<&SetupInfo>) -> Option<&'static str> {
    match info {
        Some(SetupInfo::Selected { name: None, .. }) => {
            Some("The selected iPhone isn’t visible to this Mac.")
        }
        Some(SetupInfo::Selected {
            wifi_connected: true,
            ..
        }) => Some("Connected over Wi-Fi"),
        Some(SetupInfo::Selected {
            wifi_connected: false,
            ..
        }) => Some("Wi-Fi disconnected"),
        Some(SetupInfo::NotConfigured | SetupInfo::NoDeviceSelected) => {
            Some("Pair your iPhone with this Mac and select it during setup.")
        }
        Some(SetupInfo::ConfigUnavailable) => Some("Refresh to try again."),
        None => None,
    }
}

fn show_shared_phone(ui: &mut egui::Ui) {
    let snapshot = DeviceSnapshot::get(ui.ctx());
    let info = snapshot.0.get();
    let status = shared_phone_status(info);
    let height = ui.text_style_height(&egui::TextStyle::Body)
        + ui.text_style_height(&egui::TextStyle::Small);
    let (_, (change, refresh)) = egui::containers::Sides::new()
        .height(height)
        .shrink_left()
        .show(
            ui,
            |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let name = device_label(info);
                    ui.add(egui::Label::new(name).truncate())
                        .on_hover_text(name);
                    if let Some(status) = status {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(status).small().color(theme::MUTED),
                            )
                            .wrap(),
                        );
                    }
                })
            },
            |ui| {
                let change = ui.add(theme::secondary_button("Connect iPhone…"));
                let refresh = ui
                    .add_enabled(info.is_some(), theme::secondary_button("Refresh"))
                    .on_hover_text(REFRESH_DEVICE_HELP);
                (change, refresh)
            },
        );
    if change.clicked() {
        open_page(ui.ctx(), PhonePage::Setup);
    }
    if refresh.clicked() {
        DeviceSnapshot::invalidate(ui.ctx());
        DeviceSnapshot::get(ui.ctx());
        ui.ctx().request_repaint();
    }
}

type PhoneAction<T = ()> = Arc<OnceLock<Result<T, String>>>;

#[derive(Clone, Debug)]
enum ConnectedPhone {
    Ready,
    NeedsSetup(String),
}

#[derive(Clone)]
struct PhoneForm {
    phones: Arc<OnceLock<Result<Vec<PairedPhone>, String>>>,
    draft: Option<String>,
    connect: Option<PhoneAction<ConnectedPhone>>,
    pairing: Option<PhoneAction>,
    refresh_after_pairing: bool,
    feedback: Option<String>,
}

impl PhoneForm {
    fn discover(ctx: &egui::Context) -> Self {
        Self {
            phones: start_task(
                ctx,
                iphone_setup_info::paired_phones,
                Err("Couldn’t check paired iPhones. Try Refresh iPhones.".into()),
            ),
            draft: None,
            connect: None,
            pairing: None,
            refresh_after_pairing: false,
            feedback: None,
        }
    }

    fn poll(&mut self, ctx: &egui::Context, prepare: impl FnOnce(&egui::Context, &str)) -> bool {
        if let Some(result) = self.connect.as_ref().and_then(|task| task.get()).cloned() {
            self.connect = None;
            match result {
                Ok(_) if self.draft.is_none() => *self = PhoneForm::discover(ctx),
                Ok(ConnectedPhone::NeedsSetup(device)) => {
                    ctx.data_mut(|data| data.remove::<PhoneForm>(details_id()));
                    open_page(ctx, PhonePage::Helper);
                    prepare(ctx, &device);
                    return true;
                }
                Ok(ConnectedPhone::Ready) => {
                    let name = self
                        .phones
                        .get()
                        .and_then(|r| r.as_ref().ok())
                        .and_then(|phones| {
                            phones.iter().find(|p| Some(&p.id) == self.draft.as_ref())
                        })
                        .map_or("iPhone", |p| p.name.as_str());
                    let message = format!("{name} is ready for sign-in over Wi-Fi.");
                    *self = PhoneForm::discover(ctx);
                    self.feedback = Some(message);
                }
                Err(message) => self.feedback = Some(message),
            }
        }
        if let Some(result) = self.pairing.as_ref().and_then(|task| task.get()).cloned() {
            self.pairing = None;
            if let Err(message) = result {
                self.refresh_after_pairing = false;
                self.feedback = Some(message);
            }
        }
        false
    }

    fn open_pairing(&mut self, ctx: &egui::Context) {
        self.refresh_after_pairing = true;
        self.feedback = None;
        self.pairing = Some(start_task(
            ctx,
            crate::iphone_pairing::open_pairing_window,
            Err("Couldn’t open device pairing. Try again.".into()),
        ));
    }

    fn start_connect(&mut self, ctx: &egui::Context, device: String) {
        let invalidate = ctx.clone();
        self.feedback = None;
        self.refresh_after_pairing = false;
        self.connect = Some(start_task(
            ctx,
            move || {
                let ready = iphone_setup_info::connect_phone(&device)?;
                DeviceSnapshot::invalidate(&invalidate);
                Ok(if ready {
                    ConnectedPhone::Ready
                } else {
                    ConnectedPhone::NeedsSetup(device)
                })
            },
            Err("Couldn’t connect to this iPhone. Try again.".into()),
        ));
    }

    fn suggest_phone(&mut self, snapshot: Option<&SetupInfo>) {
        if self.draft.is_some() {
            return;
        }
        let Some(Ok(phones)) = self.phones.get() else {
            return;
        };
        let phone = phones
            .iter()
            .find(|p| p.selected)
            .or_else(|| match snapshot {
                Some(SetupInfo::Selected { id, .. }) => {
                    phones.iter().find(|p| p.id.eq_ignore_ascii_case(id))
                }
                Some(SetupInfo::NotConfigured | SetupInfo::NoDeviceSelected)
                    if phones.len() == 1 =>
                {
                    phones.first()
                }
                _ => None,
            });
        self.draft = phone.map(|p| p.id.clone());
    }
}

fn show_setup(ui: &mut egui::Ui) {
    show_setup_with(ui, super::iphone_setup_guide::prepare_after_connect);
}

fn show_setup_with(ui: &mut egui::Ui, prepare: impl FnOnce(&egui::Context, &str)) {
    let id = details_id();
    let snapshot = DeviceSnapshot::get(ui.ctx());
    let mut form = ui
        .ctx()
        .data(|d| d.get_temp::<PhoneForm>(id))
        .unwrap_or_else(|| PhoneForm::discover(ui.ctx()));
    if form.poll(ui.ctx(), prepare) {
        return;
    }
    let returned_from_pairing = form.refresh_after_pairing
        && ui.input(|i| i.events.contains(&egui::Event::WindowFocused(true)));
    if form.connect.is_none() {
        form.suggest_phone(snapshot.0.get());
    }
    super::settings::section(ui, "SHARED IPHONE", |ui| {
        ui.label(
            egui::RichText::new(SHARED_IPHONE_CAPTION)
                .small()
                .color(theme::MUTED),
        );
        ui.add_space(4.0);
        let busy = form.connect.is_some();
        let mut can_connect = false;
        let draft_before = form.draft.clone();
        match form.phones.get() {
            None => {
                ui.label("Looking for paired iPhones…");
            }
            Some(Err(message)) => {
                ui.add(egui::Label::new(message.as_str()).wrap());
            }
            Some(Ok(phones)) if phones.is_empty() => {
                ui.label("No paired iPhones found.");
            }
            Some(Ok(phones)) => {
                if matches!(
                    snapshot.0.get(),
                    Some(SetupInfo::Selected { name: None, .. })
                ) && !phones.iter().any(|p| p.selected)
                {
                    ui.label("Your saved iPhone is unavailable. You can choose another.");
                }
                can_connect = ui
                    .add_enabled_ui(!busy, |ui| phone_choice(ui, phones, &mut form.draft))
                    .inner;
            }
        }
        if form.draft != draft_before {
            form.feedback = None;
        }

        ui.add_space(6.0);
        let (refresh, connect) = phone_actions(
            ui,
            !busy && form.phones.get().is_some(),
            !busy && can_connect,
            busy,
        );
        if let Some(device) = form.draft.as_ref().filter(|_| connect).cloned() {
            form.start_connect(ui.ctx(), device);
        }
        if refresh || (returned_from_pairing && form.connect.is_none()) {
            form = PhoneForm::discover(ui.ctx());
            DeviceSnapshot::invalidate(ui.ctx());
        }
        if let Some(message) = &form.feedback {
            ui.add(egui::Label::new(message.as_str()).wrap());
        }
    });

    if let Some(scan) = form.phones.get() {
        let has_phones = scan.as_ref().is_ok_and(|phones| !phones.is_empty());
        let enabled = form.pairing.is_none() && form.connect.is_none();
        ui.add_space(8.0);
        let title = if has_phones { "" } else { "PAIR YOUR IPHONE" };
        super::settings::section(ui, title, |ui| {
            let open_pairing = if has_phones {
                egui::CollapsingHeader::new("Pair another iPhone")
                    .show(ui, |ui| pairing_help(ui, enabled))
                    .body_returned
                    .unwrap_or(false)
            } else {
                pairing_help(ui, enabled)
            };
            if open_pairing {
                form.open_pairing(ui.ctx());
            }
        });
    }
    ui.ctx().data_mut(|d| d.insert_temp(id, form));
}

const SHARED_IPHONE_CAPTION: &str = "Used by all accounts on this Mac.";
const PAIRING_STEPS: [(&str, &str); 3] = [
    ("Device Hub", "Unlock your iPhone, choose + → Pair Nearby Device, then confirm Trust on your iPhone."),
    ("Older Xcode", "Open Window → Devices and Simulators. You may need a cable for the first pairing."),
    ("Wi-Fi", "Unplug any cable, keep both devices on the same Wi-Fi, then return here and choose Connect iPhone."),
];
const XCODE_URL: &str = "https://apps.apple.com/app/xcode/id497799835";
const CHOOSE_IPHONE: &str = "Choose iPhone…";
const REFRESH_DEVICE_HELP: &str = "Refresh device info";
const CONNECT_IPHONE_HELP: &str = "Connect over Wi-Fi and prepare the sign-in helper if needed.";

fn pairing_help(ui: &mut egui::Ui, enabled: bool) -> bool {
    let stacked = ui.available_width() < 300.0;
    for (index, (label, instruction)) in PAIRING_STEPS.into_iter().enumerate() {
        if index > 0 {
            ui.add_space(5.0);
        }
        let label = egui::RichText::new(label).strong();
        if stacked {
            ui.label(label);
            ui.add(egui::Label::new(instruction).wrap());
        } else {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                ui.scope(|ui| {
                    ui.set_width(88.0);
                    ui.label(label);
                });
                ui.add(egui::Label::new(instruction).wrap());
            });
        }
    }
    ui.add_space(5.0);
    ui.horizontal_wrapped(|ui| {
        let open = ui
            .add_enabled(enabled, theme::secondary_button("Open device pairing…"))
            .clicked();
        ui.hyperlink_to("Get Xcode", XCODE_URL);
        open
    })
    .inner
}

fn phone_choice(ui: &mut egui::Ui, phones: &[PairedPhone], draft: &mut Option<String>) -> bool {
    let chosen = phones
        .iter()
        .find(|phone| Some(&phone.id) == draft.as_ref());
    let popup_id = ui.make_persistent_id("paired_iphone_picker");
    let response = super::accounts::account_editor_input_scope(ui, |ui| {
        super::accounts::account_picker_button(
            ui,
            popup_id,
            chosen.map_or(CHOOSE_IPHONE, |p| p.name.as_str()),
            ui.available_width(),
        )
    })
    .inner;
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_label("Paired iPhone"));
    let frame = egui::Frame::popup(ui.style());
    let width = response.rect.width() - frame.total_margin().sum().x;
    egui::Popup::menu(&response)
        .id(popup_id)
        .width(response.rect.width())
        .frame(frame)
        .style(theme::picker_popup_style)
        .show(|ui| {
            ui.set_width(width);
            egui::ScrollArea::vertical()
                .max_height(180.0)
                .show(ui, |ui| {
                    for phone in phones {
                        let selected = chosen.is_some_and(|chosen| chosen.id == phone.id);
                        if ui
                            .add(egui::Button::selectable(selected, &phone.name).truncate())
                            .on_hover_text(&phone.name)
                            .clicked()
                        {
                            *draft = Some(phone.id.clone());
                            ui.close();
                        }
                    }
                });
        });
    if let Some(phone) = chosen {
        ui.label(
            egui::RichText::new(if phone.wifi_connected {
                "Connected over Wi-Fi"
            } else {
                "Wi-Fi disconnected"
            })
            .small()
            .color(theme::MUTED),
        );
    }
    phones.iter().any(|p| Some(&p.id) == draft.as_ref())
}

fn phone_actions(
    ui: &mut egui::Ui,
    can_refresh: bool,
    can_connect: bool,
    busy: bool,
) -> (bool, bool) {
    let refresh_title = "Refresh iPhones";
    let connect_title = if busy {
        "Connecting…"
    } else {
        "Connect iPhone"
    };
    let refresh = |ui: &mut egui::Ui| {
        ui.add_enabled(can_refresh, theme::secondary_button(refresh_title))
            .clicked()
    };
    let connect = |ui: &mut egui::Ui| {
        ui.add_enabled(can_connect, theme::primary_button(connect_title))
            .on_hover_text(CONNECT_IPHONE_HELP)
            .clicked()
    };
    let font = egui::TextStyle::Button.resolve(ui.style());
    let button_width = |title: &str| {
        ui.painter()
            .layout_no_wrap(title.into(), font.clone(), theme::TEXT)
            .size()
            .x
            .ceil()
            + 2.0 * (ui.spacing().button_padding.x + 1.0)
    };
    if ui.available_width()
        < button_width(refresh_title) + button_width(connect_title) + ui.spacing().item_spacing.x
    {
        (refresh(ui), connect(ui))
    } else {
        egui::containers::Sides::new()
            .height(28.0)
            .show(ui, refresh, connect)
    }
}

pub(crate) fn native_summary(ctx: &egui::Context) -> serde_json::Value {
    let snapshot = DeviceSnapshot::get(ctx);
    let summary = device_presentation(snapshot.0.get());
    serde_json::json!({"title":summary.title,"detail":summary.caption,"action":summary.action,
        "page":if summary.page == PhonePage::Details { "details" } else { "phones" }})
}

pub(crate) fn native_step(
    ctx: &egui::Context,
    op: &str,
    input: &serde_json::Value,
) -> anyhow::Result<serde_json::Value> {
    use serde_json::json;

    let current = || ctx.data(|d| d.get_temp::<PhonePage>(details_id()));
    let page = current();
    match (op, page) {
        ("open", None) => {
            let destination = match input["value"].as_str() {
                Some("details") => PhonePage::Details,
                Some("phones") | None => PhonePage::Setup,
                Some(_) => anyhow::bail!("Unknown iPhone setup page"),
            };
            open_page(ctx, destination);
        }
        ("leave", _) => close_details(ctx),
        ("back", Some(page)) if !super::iphone_setup_guide::busy(ctx) => {
            if page == PhonePage::Helper {
                open_page(ctx, PhonePage::Details);
            } else {
                close_details(ctx);
            }
        }
        ("phones", Some(PhonePage::Details)) => open_page(ctx, PhonePage::Setup),
        ("helper", Some(PhonePage::Details)) => open_page(ctx, PhonePage::Helper),
        ("details", Some(PhonePage::Helper)) if !super::iphone_setup_guide::busy(ctx) => {
            open_page(ctx, PhonePage::Details)
        }
        ("refreshDevice", Some(PhonePage::Details))
            if DeviceSnapshot::get(ctx).0.get().is_some() =>
        {
            DeviceSnapshot::invalidate(ctx)
        }
        _ => {}
    }
    let mut page = current();
    let selected = input["value"].as_str();
    let mut blocks = vec![];
    if page == Some(PhonePage::Setup) {
        blocks = native_phones(ctx, op, selected);
        page = current(); // Completion can advance directly to helper preparation.
    }
    let (id, title) = match page {
        None => ("closed", ""),
        Some(PhonePage::Setup) => ("phones", "iPhone connection"),
        Some(PhonePage::Details) => {
            blocks = native_details(ctx);
            ("details", "iPhone sign-in")
        }
        Some(PhonePage::Helper) => {
            blocks = super::iphone_setup_guide::native_blocks(ctx, op, selected);
            ("helper", "Set up iPhone automation")
        }
    };
    Ok(json!({"page":id, "title":title, "blocks":blocks,
        "backTitle":if page == Some(PhonePage::Helper) {"Back"} else {"Back to Settings"},
        "backEnabled":page.is_some() && !super::iphone_setup_guide::busy(ctx),
        "pendingExit":exit_work_pending(ctx)}))
}

fn native_phones(ctx: &egui::Context, op: &str, selected: Option<&str>) -> Vec<serde_json::Value> {
    use crate::macos_native_phone::{
        block, button, caption, choice, primary_button, status_text, text,
    };
    use serde_json::json;

    let mut form = ctx
        .data(|d| d.get_temp::<PhoneForm>(details_id()))
        .unwrap_or_else(|| PhoneForm::discover(ctx));
    if form.poll(ctx, super::iphone_setup_guide::prepare_after_connect) {
        return vec![];
    }
    let can_choose = form.connect.is_none();
    let discovery_ready = form.phones.get().is_some();
    if can_choose
        && ((op == "refreshPhones" && discovery_ready)
            || (op == "focus" && form.refresh_after_pairing))
    {
        form = PhoneForm::discover(ctx);
        DeviceSnapshot::invalidate(ctx);
    }
    let snapshot = DeviceSnapshot::get(ctx);
    if can_choose {
        form.suggest_phone(snapshot.0.get());
        let phones = form.phones.get().and_then(|r| r.as_ref().ok());
        match op {
            "pair" if form.pairing.is_none() && discovery_ready => form.open_pairing(ctx),
            "selectPhone"
                if selected != form.draft.as_deref()
                    && phones.is_some_and(|list| {
                        list.iter().any(|p| Some(p.id.as_str()) == selected)
                    }) =>
            {
                form.draft = selected.map(str::to_owned);
                form.feedback = None;
            }
            "connect" => {
                if let Some(phone) =
                    phones.and_then(|list| list.iter().find(|p| Some(&p.id) == form.draft.as_ref()))
                {
                    form.start_connect(ctx, phone.id.clone());
                }
            }
            _ => {}
        }
    }
    let busy = form.connect.is_some();
    let mut introduction = caption(SHARED_IPHONE_CAPTION);
    introduction["spaceAfter"] = 4.into();
    let mut rows = vec![introduction];
    let mut has_phones = false;
    let mut can_connect = false;
    match form.phones.get() {
        None => rows.push(status_text("discovery", "Looking for paired iPhones…")),
        Some(Err(message)) => rows.push(status_text("discovery", message)),
        Some(Ok(phones)) if phones.is_empty() => {
            rows.push(status_text("discovery", "No paired iPhones found."))
        }
        Some(Ok(phones)) => {
            has_phones = true;
            if matches!(
                snapshot.0.get(),
                Some(SetupInfo::Selected { name: None, .. })
            ) && !phones.iter().any(|p| p.selected)
            {
                rows.push(text(
                    "Your saved iPhone is unavailable. You can choose another.",
                ));
            }
            let mut picker = choice(
                "Paired iPhone",
                "selectPhone",
                CHOOSE_IPHONE,
                !busy,
                form.draft.as_deref(),
                phones
                    .iter()
                    .map(|p| json!({"id":p.id, "title":p.name, "help":p.name}))
                    .collect(),
            );
            picker["showsLabel"] = false.into();
            picker["wrapsOptions"] = false.into();
            rows.push(picker);
            if let Some(phone) = phones.iter().find(|p| Some(&p.id) == form.draft.as_ref()) {
                can_connect = true;
                let mut status = caption(if phone.wifi_connected {
                    "Connected over Wi-Fi"
                } else {
                    "Wi-Fi disconnected"
                });
                status["labelID"] = "wifi".into();
                rows.push(status);
            }
        }
    }
    let mut refresh = button(
        "Refresh iPhones",
        "refreshPhones",
        !busy && form.phones.get().is_some(),
    );
    refresh["startSides"] = true.into();
    refresh["spaceBefore"] = 6.into();
    rows.push(refresh);
    let mut connect = primary_button(
        if busy {
            "Connecting…"
        } else {
            "Connect iPhone"
        },
        "connect",
        !busy && can_connect,
    );
    connect["help"] = CONNECT_IPHONE_HELP.into();
    rows.push(connect);
    if let Some(message) = &form.feedback {
        rows.push(status_text("connectionFeedback", message));
    }
    let mut blocks = vec![block("SHARED IPHONE", rows)];
    if form.phones.get().is_some() {
        let mut help: Vec<_> = PAIRING_STEPS
            .into_iter()
            .map(|(label, text)| json!({"kind":"step","label":label,"text":text}))
            .collect();
        let mut open = button(
            "Open device pairing…",
            "pair",
            !busy && form.pairing.is_none(),
        );
        open["spaceBefore"] = 5.into();
        help.push(open);
        help.push(json!({"kind":"link","text":"Get Xcode","url":XCODE_URL}));
        if has_phones {
            let disclosure = json!({"kind":"disclosure","text":"Pair another iPhone","rows":help});
            let mut pairing = block("", vec![disclosure]);
            pairing["card"] = true.into();
            blocks.push(pairing);
        } else {
            blocks.push(block("PAIR YOUR IPHONE", help));
        }
    }
    ctx.data_mut(|d| d.insert_temp(details_id(), form));
    blocks
}

fn native_details(ctx: &egui::Context) -> Vec<serde_json::Value> {
    use crate::macos_native_phone::{block, button, caption, status_text};
    use serde_json::json;
    let snapshot = DeviceSnapshot::get(ctx);
    let info = snapshot.0.get();
    let name = device_label(info);
    let mut device =
        vec![json!({"kind":"text","labelID":"deviceName","text":name,"help":name,"truncate":true})];
    if let Some(status) = shared_phone_status(info) {
        let mut row = caption(status);
        row["labelID"] = "deviceStatus".into();
        device.push(row);
    }
    let mut refresh = button("Refresh", "refreshDevice", info.is_some());
    refresh["help"] = REFRESH_DEVICE_HELP.into();
    let mut shared = block("SHARED IPHONE", device);
    shared["trailingActions"] = json!([button("Connect iPhone…", "phones", true), refresh]);
    let mut authenticator = Vec::new();
    if let Some(message) = helper_status(info) {
        authenticator.push(status_text("helperStatus", message));
    }
    authenticator.push(button("Set up automation…", "helper", true));
    for (label, description) in SIGN_IN_STEPS {
        authenticator.push(json!({"kind":"step","label":label,"text":description}));
    }
    vec![
        shared,
        block("MICROSOFT AUTHENTICATOR", authenticator),
        block(
            "",
            vec![caption(
                "In Accounts, open an account and turn on 2FA → Use iPhone.",
            )],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_rect(frame: &egui::FullOutput, text: &str) -> Option<egui::Rect> {
        frame.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(t) if t.galley.text() == text => Some(t.visual_bounding_rect()),
            _ => None,
        })
    }

    #[test]
    fn middle_click_on_the_pairing_help_link_opens_xcode() {
        let ctx = egui::Context::default();
        let render = |events| {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    assert!(!pairing_help(ui, false));
                },
            )
        };
        let pos = text_rect(&render(vec![]), "Get Xcode").unwrap().center();
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Middle,
            pressed,
            modifiers: Default::default(),
        };
        let clicked = render(vec![
            egui::Event::PointerMoved(pos),
            press(true),
            press(false),
        ]);
        assert!(clicked.platform_output.commands.iter().any(
            |command| matches!(command, egui::OutputCommand::OpenUrl(open) if open.url == XCODE_URL)
        ));
    }

    fn click_events(frame: &egui::FullOutput, label: &str) -> Vec<egui::Event> {
        let pos = text_rect(frame, label)
            .unwrap_or_else(|| panic!("missing {label}"))
            .center();
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        vec![egui::Event::PointerMoved(pos), press(true), press(false)]
    }

    fn check_option_hover(
        open: &egui::FullOutput,
        label: &str,
        mut render: impl FnMut(Vec<egui::Event>) -> egui::FullOutput,
    ) {
        let idle = text_rect(open, label).expect("option in the open picker");
        render(vec![egui::Event::PointerMoved(idle.center())]);
        let hover = render(vec![]);
        assert_eq!(
            text_rect(&hover, label),
            Some(idle),
            "{label} moved on hover"
        );
        let highlighted = |frame: &egui::FullOutput| {
            frame.shapes.iter().any(|clipped| {
                matches!(&clipped.shape, egui::Shape::Rect(row)
                    if row.fill == theme::SURFACE && row.rect.contains_rect(idle))
            })
        };
        assert!(highlighted(&hover), "{label} must be visibly highlighted");
        render(vec![egui::Event::PointerGone]);
        let outside = render(vec![]);
        assert_eq!(text_rect(&outside, label), Some(idle));
        assert!(!highlighted(&outside));
    }

    #[test]
    fn pairing_completion_keeps_a_pending_disclosure_click() {
        let ctx = egui::Context::default();
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        let pairing = PhoneAction::default();
        let form = PhoneForm {
            phones: Arc::new(OnceLock::from(Ok(vec![PairedPhone {
                id: "fixture".into(),
                name: "Fixture iPhone".into(),
                wifi_connected: false,
                selected: false,
            }]))),
            draft: None,
            connect: None,
            pairing: Some(pairing.clone()),
            refresh_after_pairing: false,
            feedback: None,
        };
        ctx.data_mut(|data| {
            data.insert_temp(
                egui::Id::new("iphone_setup_info"),
                DeviceSnapshot::default(),
            );
            data.insert_temp(details_id(), form);
        });
        let draw = |events| {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| show_setup_with(ui, |_, _| panic!("Disclosure cannot start setup")),
            )
        };
        draw(vec![]);
        let initial = draw(vec![]);
        assert!(text_rect(&initial, "Open device pairing…").is_none());
        let pair = text_rect(&initial, "Pair another iPhone").unwrap();
        assert!(text_rect(&initial, "Connect iPhone").unwrap().bottom() < pair.top());
        let mut click = click_events(&initial, "Pair another iPhone");
        let release = click.pop().unwrap();
        draw(click);
        pairing.set(Ok(())).unwrap();
        draw(vec![]);
        draw(vec![release]);
        assert!(text_rect(&draw(vec![]), "Open device pairing…").is_some());
    }

    #[test]
    fn resolving_the_saved_phone_keeps_a_pending_picker_click() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        let snapshot = DeviceSnapshot::default();
        let phone = PairedPhone {
            id: "fixture".into(),
            name: "Saved iPhone".into(),
            wifi_connected: true,
            selected: false,
        };
        let other = PairedPhone {
            id: "fixture-other".into(),
            name: "Other iPhone".into(),
            ..phone.clone()
        };
        let pairing = PhoneAction::default();
        let form = PhoneForm {
            phones: Arc::new(OnceLock::from(Ok(vec![phone.clone(), other]))),
            draft: None,
            connect: None,
            pairing: Some(pairing.clone()),
            refresh_after_pairing: false,
            feedback: None,
        };
        ctx.data_mut(|data| {
            data.insert_temp(egui::Id::new("iphone_setup_info"), snapshot.clone());
            data.insert_temp(details_id(), form);
        });
        let draw = |events| {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(400.0);
                    show_setup_with(ui, |_, _| {
                        panic!("Opening a picker cannot start helper setup")
                    });
                },
            )
        };
        draw(vec![]);
        let mut click = click_events(&draw(vec![]), CHOOSE_IPHONE);
        let release = click.pop().unwrap();
        draw(click);
        snapshot
            .0
            .set(SetupInfo::Selected {
                id: phone.id,
                name: Some(phone.name),
                wifi_connected: true,
                helper_files: HelperFiles::Current,
            })
            .unwrap();
        assert!(text_rect(&draw(vec![]), "Saved iPhone").is_some());
        draw(vec![release]);
        assert!(text_rect(&draw(vec![]), "Other iPhone").is_some());
        let message = "Couldn’t open device pairing. Try again.";
        pairing.set(Err(message.into())).unwrap();
        let updated = draw(vec![]);
        assert!(text_rect(&updated, "Other iPhone").is_some());
        assert!(text_rect(&updated, message).is_some());
    }

    #[test]
    fn choosing_between_two_iphones_requires_an_explicit_selection_and_connect() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        let phones = [
            PairedPhone {
                id: "AAAAAAAA-1234567890000001".into(),
                name: "Work iPhone".into(),
                wifi_connected: true,
                selected: false,
            },
            PairedPhone {
                id: "AAAAAAAA-1234567890000002".into(),
                name: "Personal iPhone".into(),
                wifi_connected: false,
                selected: false,
            },
        ];
        let mut draft = None;
        let mut requests = Vec::new();
        let mut frame = |events| {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(300.0);
                    let can_connect = phone_choice(ui, &phones, &mut draft);
                    if phone_actions(ui, true, can_connect, false).1 {
                        requests.push(draft.clone());
                    }
                },
            )
        };
        frame(vec![]);
        let initial = frame(vec![]);
        let field = text_rect(&initial, "Choose iPhone…").unwrap();
        let field_outline = |frame: &egui::FullOutput| {
            frame.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect)
                    if rect.rect.contains_rect(field)
                        && (rect.rect.height() - 28.0).abs() < 1.0 =>
                {
                    Some((rect.fill, rect.stroke, rect.rect.width()))
                }
                _ => None,
            })
        };
        let (fill, stroke, width) = field_outline(&initial).unwrap();
        assert_eq!(fill, egui::Color32::WHITE);
        assert_eq!(stroke, egui::Stroke::new(1.0, theme::STROKE));
        assert!(
            (width - 300.0).abs() < 1.0,
            "The device field should fill its card"
        );
        let refresh = text_rect(&initial, "Refresh iPhones").unwrap();
        let save = text_rect(&initial, "Connect iPhone").unwrap();
        assert!(
            (refresh.center().y - save.center().y).abs() < 2.0 && refresh.right() < save.left()
        );
        frame(click_events(&initial, "Connect iPhone"));
        frame(click_events(&initial, "Choose iPhone…"));
        let open = frame(vec![]);
        assert_eq!(
            field_outline(&open).unwrap().1,
            ctx.global_style().visuals.selection.stroke
        );
        assert!(text_rect(&open, &phones[0].id).is_none());
        check_option_hover(&open, "Work iPhone", &mut frame);
        frame(click_events(&open, "Work iPhone"));
        let selected = frame(vec![]);
        assert!(text_rect(&selected, "Connected over Wi-Fi").is_some());
        frame(click_events(&selected, "Connect iPhone"));
        assert_eq!(requests, vec![Some(phones[0].id.clone())]);
    }

    #[test]
    fn connection_actions_and_pairing_steps_fit_the_available_width() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        for width in [192.0, 300.0, 500.0] {
            let frame = ctx.run_ui(Default::default(), |ui| {
                ui.set_width(width);
                phone_actions(ui, true, true, false);
                pairing_help(ui, true);
            });
            let refresh = text_rect(&frame, "Refresh iPhones").unwrap();
            let connect = text_rect(&frame, "Connect iPhone").unwrap();
            if width == 192.0 {
                assert!(refresh.bottom() < connect.top());
            } else {
                assert!((refresh.center().y - connect.center().y).abs() < 2.0);
                assert!(refresh.right() < connect.left());
            }
            for (label, instruction) in PAIRING_STEPS {
                let title = text_rect(&frame, label).unwrap();
                let detail = text_rect(&frame, instruction).unwrap();
                if width < 300.0 {
                    assert!(title.bottom() <= detail.top());
                } else {
                    assert!((title.top() - detail.top()).abs() < 2.0);
                    assert!((detail.left() - title.left() - 102.0).abs() < 3.0);
                }
                assert!(detail.right() <= title.left() + width + 1.0);
            }
        }
    }

    #[test]
    fn only_unsaved_setups_suggest_the_sole_phone() {
        let phone = PairedPhone {
            id: "AAAAAAAA-1234567890000001".into(),
            name: "Work iPhone".into(),
            wifi_connected: false,
            selected: false,
        };
        let mut form = PhoneForm {
            phones: Arc::new(OnceLock::from(Ok(vec![phone.clone()]))),
            draft: None,
            connect: None,
            pairing: None,
            refresh_after_pairing: false,
            feedback: None,
        };
        form.suggest_phone(None);
        assert_eq!(form.draft, None);
        let offline = SetupInfo::Selected {
            id: "AAAAAAAA-1234567890000002".into(),
            name: None,
            helper_files: HelperFiles::NotInstalled,
            wifi_connected: false,
        };
        form.suggest_phone(Some(&offline));
        assert_eq!(form.draft, None);
        form.suggest_phone(Some(&SetupInfo::NotConfigured));
        assert_eq!(form.draft.as_ref(), Some(&phone.id));
        let other = PairedPhone {
            id: "AAAAAAAA-1234567890000003".into(),
            ..phone.clone()
        };
        form.phones = Arc::new(OnceLock::from(Ok(vec![phone.clone(), other.clone()])));
        form.draft = None;
        form.suggest_phone(Some(&SetupInfo::NoDeviceSelected));
        assert_eq!(form.draft, None);
        let saved = SetupInfo::Selected {
            id: other.id.clone(),
            name: Some(other.name.clone()),
            wifi_connected: true,
            helper_files: HelperFiles::NotInstalled,
        };
        form.suggest_phone(Some(&saved));
        assert_eq!(form.draft.as_ref(), Some(&other.id));
        form.draft = Some(phone.id.clone());
        form.suggest_phone(Some(&saved));
        assert_eq!(form.draft.as_ref(), Some(&phone.id));
    }

    #[test]
    fn connecting_an_unprepared_iphone_continues_to_setup_exactly_once() {
        let ctx = egui::Context::default();
        let phone = PairedPhone {
            id: "AAAAAAAA-1234567890000001".into(),
            name: "Work iPhone".into(),
            wifi_connected: true,
            selected: true,
        };
        let snapshot = SetupInfo::Selected {
            id: phone.id.clone(),
            name: Some(phone.name.clone()),
            wifi_connected: true,
            helper_files: HelperFiles::NotInstalled,
        };
        let result = Arc::new(OnceLock::new());
        let form = PhoneForm {
            phones: Arc::new(OnceLock::from(Ok(vec![phone.clone()]))),
            draft: Some(phone.id.clone()),
            connect: Some(result.clone()),
            pairing: None,
            refresh_after_pairing: false,
            feedback: None,
        };
        ctx.data_mut(|data| {
            data.insert_temp(
                egui::Id::new("iphone_setup_info"),
                DeviceSnapshot(Arc::new(OnceLock::from(snapshot))),
            );
            data.insert_temp(details_id(), form);
            data.insert_temp(details_id(), PhonePage::Setup);
        });
        let mut setups = Vec::new();
        let mut frame = || {
            ctx.run_ui(Default::default(), |ui| {
                if ui.ctx().data(|d| d.get_temp::<PhonePage>(details_id()))
                    == Some(PhonePage::Setup)
                {
                    show_setup_with(ui, |_, device| setups.push(device.to_owned()));
                }
            })
        };
        let pending = frame();
        assert!(text_rect(&pending, "Set up automation…").is_none());
        result
            .set(Ok(ConnectedPhone::NeedsSetup(phone.id.clone())))
            .unwrap();
        frame();
        frame();
        assert_eq!(setups, [phone.id]);
        assert!(ctx.data(|d| d.get_temp::<PhonePage>(details_id())) == Some(PhonePage::Helper));
    }

    #[test]
    fn connection_status_refresh_opens_the_current_page_on_release() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let draw = |connected: Option<bool>, events| {
            let snapshot = DeviceSnapshot::default();
            if let Some(connected) = connected {
                snapshot
                    .0
                    .set(SetupInfo::Selected {
                        id: "fixture".into(),
                        name: Some("Test phone".into()),
                        wifi_connected: connected,
                        helper_files: HelperFiles::Current,
                    })
                    .unwrap();
            }
            ctx.data_mut(|data| data.insert_temp(egui::Id::new("iphone_setup_info"), snapshot));
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(400.0);
                    summary(ui);
                },
            )
        };
        for (initial, title) in [(Some(false), "Sign-in details…"), (None, "Connect iPhone…")] {
            ctx.data_mut(|data| data.remove::<PhonePage>(details_id()));
            draw(initial, vec![]);
            let mut click = click_events(&draw(initial, vec![]), title);
            let release = click.pop().unwrap();
            draw(initial, click);
            draw(Some(true), vec![]);
            draw(Some(true), vec![release]);
            assert!(
                ctx.data(|data| data.get_temp::<PhonePage>(details_id()))
                    == Some(PhonePage::Details)
            );
        }
    }

    #[test]
    fn opening_while_the_settings_summary_is_loading_stays_on_the_clicked_page() {
        let ctx = egui::Context::default();
        let snapshot = DeviceSnapshot::default();
        // The previous connection write also makes the synthetic form survive a page
        // transition, so neither phone discovery nor a real connection runs in this test.
        let form = PhoneForm {
            phones: Default::default(),
            draft: None,
            connect: Some(Default::default()),
            pairing: None,
            refresh_after_pairing: false,
            feedback: None,
        };
        ctx.data_mut(|d| {
            d.insert_temp(egui::Id::new("iphone_setup_info"), snapshot.clone());
            d.insert_temp(details_id(), form);
        });
        assert_eq!(native_summary(&ctx)["title"], "Checking…");
        assert!(Arc::ptr_eq(&snapshot.0, &DeviceSnapshot::get(&ctx).0));
        let page = native_step(&ctx, "open", &serde_json::json!({})).unwrap();
        assert_eq!(page["page"], "phones");
        snapshot
            .0
            .set(SetupInfo::Selected {
                id: "fixture".into(),
                name: Some("Fixture".into()),
                wifi_connected: true,
                helper_files: HelperFiles::Current,
            })
            .unwrap();
        assert_eq!(native_summary(&ctx)["page"], "details");
        assert_eq!(
            native_step(&ctx, "tick", &serde_json::Value::Null).unwrap()["page"],
            "phones"
        );
        assert!(Arc::ptr_eq(&snapshot.0, &DeviceSnapshot::get(&ctx).0));
    }

    #[test]
    fn native_wizard_uses_device_eligibility_and_drains_a_departed_connection() {
        use serde_json::json;
        let ctx = egui::Context::default();
        let call = |op, input| native_step(&ctx, op, &input).unwrap();
        set_connected_phone_for_test(&ctx);
        let summary = native_summary(&ctx);
        assert_eq!(summary["page"], "details");
        let cached = DeviceSnapshot::get(&ctx);
        let details = call("open", json!({"value":summary["page"]}));
        assert!(Arc::ptr_eq(&cached.0, &DeviceSnapshot::get(&ctx).0));
        assert_eq!(details["page"], "details");
        assert_eq!(details["blocks"][0]["rows"][0]["text"], "Test iPhone");
        assert_eq!(details["blocks"][0]["rows"][0]["help"], "Test iPhone");
        let steps = details["blocks"][1]["rows"].as_array().unwrap();
        for (label, description) in SIGN_IN_STEPS {
            assert!(steps
                .iter()
                .any(|r| r["kind"] == "step" && r["label"] == label && r["text"] == description));
        }
        let actions = &details["blocks"][0]["trailingActions"];
        assert_eq!(actions[0]["action"], "phones");
        assert_eq!(actions[1]["action"], "refreshDevice");
        assert_eq!(actions[1]["help"], REFRESH_DEVICE_HELP);
        assert_eq!(call("back", json!({}))["page"], "closed");

        open_page(&ctx, PhonePage::Setup);
        let phones = ["one", "two"]
            .map(|id| PairedPhone {
                id: id.into(),
                name: format!("Phone {id}"),
                wifi_connected: true,
                selected: false,
            })
            .to_vec();
        let form = PhoneForm {
            phones: Arc::new(OnceLock::from(Ok(phones))),
            draft: None,
            connect: None,
            pairing: None,
            refresh_after_pairing: false,
            feedback: None,
        };
        ctx.data_mut(|d| {
            d.insert_temp(
                details_id(),
                PhoneForm {
                    phones: Arc::new(OnceLock::from(Ok(vec![]))),
                    ..form.clone()
                },
            );
        });
        let no_phones = call("tick", json!({}));
        let rows = no_phones["blocks"][0]["rows"].as_array().unwrap();
        assert_eq!(rows[0]["text"], SHARED_IPHONE_CAPTION);
        assert_eq!(rows[0]["muted"], true);
        assert!(rows
            .windows(2)
            .any(|group| group[0]["action"] == "refreshPhones"
                && group[0]["startSides"] == true
                && group[1]["action"] == "connect"
                && group[1]["enabled"] == false));
        let pairing = &no_phones["blocks"][1];
        assert_eq!(pairing["title"], "PAIR YOUR IPHONE");
        assert_eq!(pairing["rows"][0]["label"], PAIRING_STEPS[0].0);
        assert!(pairing["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["action"] == "pair"));
        ctx.data_mut(|d| d.insert_temp(details_id(), form));
        let paired = call("tick", json!({}));
        let picker = paired["blocks"][0]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["action"] == "selectPhone")
            .unwrap();
        assert_eq!(picker["text"], "Paired iPhone");
        assert_eq!(picker["showsLabel"], false);
        assert_eq!(paired["blocks"][1]["card"], true);
        assert_eq!(paired["blocks"][1]["rows"][0]["kind"], "disclosure");
        let connect_enabled = |view: serde_json::Value| {
            let connect = view["blocks"][0]["rows"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["action"] == "connect")
                .unwrap();
            assert_eq!(connect["help"], CONNECT_IPHONE_HELP);
            assert_eq!(connect["primary"], true);
            connect["enabled"] == true
        };
        assert!(!connect_enabled(call("tick", json!({}))));
        assert!(!connect_enabled(call(
            "selectPhone",
            json!({"value":"missing"})
        )));
        assert!(connect_enabled(call("selectPhone", json!({"value":"two"}))));
        ctx.data_mut(|d| {
            let mut form = d.get_temp::<PhoneForm>(details_id()).unwrap();
            form.feedback = Some("Fixture connection error".into());
            d.insert_temp(details_id(), form);
        });
        assert!(call("selectPhone", json!({"value":"two"}))["blocks"]
            .to_string()
            .contains("Fixture connection error"));
        assert!(!call("selectPhone", json!({"value":"one"}))["blocks"]
            .to_string()
            .contains("Fixture connection error"));
        assert!(connect_enabled(call("selectPhone", json!({"value":"two"}))));
        let result = Arc::new(OnceLock::new());
        ctx.data_mut(|d| {
            let mut form = d.get_temp::<PhoneForm>(details_id()).unwrap();
            assert_eq!(form.draft.as_deref(), Some("two"));
            form.connect = Some(result.clone());
            d.insert_temp(details_id(), form);
        });
        assert!(!connect_enabled(call(
            "selectPhone",
            json!({"value":"one"})
        )));
        let closed = call("leave", json!({}));
        assert_eq!(closed["page"], "closed");
        assert_eq!(closed["pendingExit"], true);
        result
            .set(Ok(ConnectedPhone::NeedsSetup("two".into())))
            .unwrap();
        let done = call("tick", json!({}));
        assert_eq!(done["pendingExit"], false);
        assert_eq!(done["page"], "closed");
    }

    #[test]
    fn leaving_connection_waits_for_the_selected_phone_write() {
        let ctx = egui::Context::default();
        let result = Arc::new(OnceLock::new());
        let form = PhoneForm {
            phones: Default::default(),
            draft: Some("test-phone".into()),
            connect: Some(result.clone()),
            pairing: None,
            refresh_after_pairing: false,
            feedback: None,
        };
        ctx.data_mut(|data| data.insert_temp(details_id(), form));
        close_details(&ctx);
        assert!(exit_work_pending(&ctx));
        assert!(ctx.data(|data| data
            .get_temp::<PhoneForm>(details_id())
            .unwrap()
            .draft
            .is_none()));
        result.set(Ok(ConnectedPhone::Ready)).unwrap();
        assert!(!exit_work_pending(&ctx));
    }

    #[test]
    fn connection_failure_keeps_the_phone_available_for_retry() {
        let ctx = egui::Context::default();
        let phone = PairedPhone {
            id: "AAAAAAAA-1234567890000001".into(),
            name: "Work iPhone".into(),
            wifi_connected: false,
            selected: false,
        };
        let snapshot = DeviceSnapshot(Arc::new(OnceLock::from(SetupInfo::NotConfigured)));
        let result = Arc::new(OnceLock::new());
        let form = PhoneForm {
            phones: Arc::new(OnceLock::from(Ok(vec![phone.clone()]))),
            draft: Some(phone.id.clone()),
            connect: Some(result.clone()),
            pairing: None,
            refresh_after_pairing: false,
            feedback: None,
        };
        ctx.data_mut(|d| {
            d.insert_temp(egui::Id::new("iphone_setup_info"), snapshot);
            d.insert_temp(details_id(), form);
        });
        let frame = || {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.set_width(440.0);
                show_setup(ui);
            })
        };
        frame();
        assert!(text_rect(&frame(), "Connecting…").is_some());
        result
            .set(Err("Unlock your iPhone and try again.".into()))
            .unwrap();
        let retry = frame();
        assert!(text_rect(&retry, "Unlock your iPhone and try again.").is_some());
        assert!(text_rect(&retry, "Connect iPhone").is_some());
        let form = ctx.data(|d| d.get_temp::<PhoneForm>(details_id())).unwrap();
        assert_eq!(form.draft, Some(phone.id));
        assert!(form.connect.is_none());
    }

    #[test]
    fn first_run_settings_link_and_setup_statuses_explain_the_next_step() {
        let cases = [
            (
                SetupInfo::NotConfigured,
                Ok(vec![]),
                "No iPhone selected",
                "Connect over Wi-Fi with Xcode",
                "No paired iPhones found.",
            ),
            (
                SetupInfo::NoDeviceSelected,
                Err("Open Xcode on this Mac.".into()),
                "No iPhone selected",
                "Connect over Wi-Fi with Xcode",
                "Open Xcode on this Mac.",
            ),
        ];
        for (info, scan, title, caption, status) in cases {
            let ctx = egui::Context::default();
            let snapshot = DeviceSnapshot::default();
            snapshot.0.set(info).unwrap();
            ctx.data_mut(|d| d.insert_temp(egui::Id::new("iphone_setup_info"), snapshot));
            let frame = |events| {
                ctx.run_ui(
                    egui::RawInput {
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        ui.set_width(440.0);
                        if show_if_open(ui).is_none() {
                            summary(ui)
                        }
                    },
                )
            };
            frame(vec![]);
            let home = frame(vec![]);
            assert!(text_rect(&home, title).is_some(), "{title}");
            assert!(text_rect(&home, caption).is_some(), "{caption}");
            frame(click_events(&home, "Connect iPhone…"));
            let form = PhoneForm {
                phones: Arc::new(OnceLock::from(scan)),
                draft: None,
                connect: None,
                pairing: None,
                refresh_after_pairing: false,
                feedback: None,
            };
            ctx.data_mut(|d| d.insert_temp(details_id(), form));
            frame(vec![]);
            let setup = frame(vec![]);
            assert!(text_rect(&setup, "SETUP GUIDE").is_none());
            assert!(text_rect(&setup, "Mac requirements").is_none());
            for text in [
                "SHARED IPHONE",
                "PAIR YOUR IPHONE",
                "Refresh iPhones",
                "Open device pairing…",
                "Get Xcode",
                status,
            ] {
                assert!(text_rect(&setup, text).is_some(), "{text}");
            }
        }
    }

    #[test]
    fn shared_device_details_return_to_settings_and_preserve_the_selected_offline_phone() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let view = DeviceSnapshot::default();
        view.0
            .set(SetupInfo::Selected {
                id: "AAAAAAAA-1234567890000001".into(),
                name: Some("Work iPhone".into()),
                wifi_connected: false,
                helper_files: HelperFiles::Current,
            })
            .unwrap();
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("iphone_setup_info"), view));
        let frame = |events| {
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(420.0);
                    if show_if_open(ui).is_none() {
                        summary(ui);
                    }
                },
            )
        };
        let text_rect = |frame: &egui::FullOutput, label: &str| {
            frame.shapes.iter().find_map(|item| match &item.shape {
                egui::Shape::Text(t) if t.galley.text() == label => Some(t.visual_bounding_rect()),
                _ => None,
            })
        };
        frame(vec![]);
        let home = frame(vec![]);
        let phone = text_rect(&home, "Work iPhone").unwrap();
        let caption = text_rect(&home, "Wi-Fi disconnected").unwrap();
        let details_label = text_rect(&home, "Sign-in details…").unwrap();
        let button = home
            .shapes
            .iter()
            .find_map(|item| match &item.shape {
                egui::Shape::Rect(rect)
                    if rect.stroke.color == theme::STROKE
                        && rect.rect.contains_rect(details_label) =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .expect("the details action should use the outlined button style");
        assert!(button.height() >= 28.0);
        assert!(phone.right().max(caption.right()) < button.left());
        assert!((button.center().y - phone.union(caption).center().y).abs() <= 2.0);
        let click_button = |output: &egui::FullOutput, label: &str| {
            let pos = text_rect(output, label).unwrap().center();
            let click = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            frame(vec![
                egui::Event::PointerMoved(pos),
                click(true),
                click(false),
            ]);
        };
        click_button(&home, "Sign-in details…");
        let details = frame(vec![]);
        for label in [
            "Work iPhone",
            "iPhone sign-in",
            "Wi-Fi disconnected",
            "Refresh",
            "Before sign-in",
            "On your Mac",
            "On your iPhone",
        ] {
            assert!(text_rect(&details, label).is_some(), "{label}");
        }
        click_button(&details, "Back to Settings");
        let home = frame(vec![]);
        assert!(text_rect(&home, "Work iPhone").is_some());
        for modifiers in [
            egui::Modifiers::NONE,
            egui::Modifiers::SHIFT,
            egui::Modifiers::ALT,
            egui::Modifiers::SHIFT | egui::Modifiers::ALT,
        ] {
            click_button(&frame(vec![]), "Sign-in details…");
            frame(vec![]);
            frame(vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }]);
            assert!(text_rect(&frame(vec![]), "Sign-in details…").is_some());
        }
    }
}
