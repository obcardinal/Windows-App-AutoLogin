//! AppKit presents the same in-process phone setup state used by the original settings UI.
//! The context stores the forms and background completions; it never creates an egui window.
use eframe::egui;
use serde_json::{json, Value};

static CONTEXT: std::sync::LazyLock<egui::Context> =
    std::sync::LazyLock::new(egui::Context::default);

/// Project the cached discovery snapshot, including its pending state. Only a
/// missing or explicitly invalidated snapshot starts device discovery.
pub(crate) fn summary() -> Value {
    crate::ui::iphone_sign_in::native_summary(&CONTEXT)
}

pub(super) fn step(op: &str, input: &Value) -> anyhow::Result<Value> {
    crate::ui::iphone_sign_in::native_step(&CONTEXT, op, input)
}

pub(crate) fn text(value: &str) -> Value {
    json!({"kind":"text","text":value})
}

pub(crate) fn status_text(id: &str, value: &str) -> Value {
    json!({"kind":"text","labelID":id,"text":value})
}

pub(crate) fn caption(value: &str) -> Value {
    json!({"kind":"text","text":value,"muted":true})
}

pub(crate) fn button(label: &str, action: &str, enabled: bool) -> Value {
    json!({"kind":"button","text":label,"action":action,"enabled":enabled})
}

pub(crate) fn primary_button(label: &str, action: &str, enabled: bool) -> Value {
    let mut row = button(label, action, enabled);
    row["primary"] = true.into();
    row
}

pub(crate) fn choice(
    label: &str,
    action: &str,
    placeholder: &str,
    enabled: bool,
    selected: Option<&str>,
    options: Vec<Value>,
) -> Value {
    json!({"kind":"choice","text":label,"action":action,"placeholder":placeholder,"enabled":enabled,
        "selected":selected,"options":options})
}

pub(crate) fn block(title: &str, rows: Vec<Value>) -> Value {
    json!({"title":title,"rows":rows})
}
