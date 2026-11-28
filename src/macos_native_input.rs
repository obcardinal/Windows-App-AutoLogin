#[path = "macos_email_history.rs"]
mod email_history;

#[no_mangle]
unsafe extern "C" fn waal_monogram_colors(
    bytes: *const u8,
    length: usize,
) -> windows_app_autologin::account_monogram::MonogramColors {
    let email = if bytes.is_null() {
        ""
    } else {
        std::str::from_utf8(unsafe { std::slice::from_raw_parts(bytes, length) }).unwrap_or_default()
    };
    windows_app_autologin::account_monogram::colors_for_email(email)
}

fn default_monospace_font() -> &'static [u8] {
    use eframe::egui::{FontData, FontDefinitions, FontFamily};
    use std::sync::{Arc, OnceLock};
    static FACE: OnceLock<Arc<FontData>> = OnceLock::new();
    &FACE
        .get_or_init(|| {
            let mut fonts = FontDefinitions::default();
            let name = &fonts.families[&FontFamily::Monospace][0];
            fonts
                .font_data
                .remove(name)
                .expect("bundled monospace font")
        })
        .font
}

// Both renderers use the assets compiled into the executable, including in a
// standalone fixture without a Resources directory or an installed font.
#[no_mangle]
unsafe extern "C" fn waal_ui_asset(name: *const std::ffi::c_char, length: &mut usize) -> *const u8 {
    *length = 0;
    if name.is_null() {
        return std::ptr::null();
    }
    macro_rules! icons {
        ($name:expr, $($icon:literal),+) => {
            match $name {
                "InterVariable" => include_bytes!("../assets/fonts/InterVariable.ttf").as_slice(),
                "monospace" => default_monospace_font(),
                "contact-telegram" => include_bytes!("../assets/about/contact-telegram.svg").as_slice(),
                $($icon => include_bytes!(concat!("../assets/icons/", $icon, ".svg")).as_slice(),)+
                _ => return std::ptr::null(),
            }
        };
    }
    let Ok(name) = unsafe { std::ffi::CStr::from_ptr(name) }.to_str() else {
        return std::ptr::null();
    };
    let bytes = icons!(
        name,
        "activity",
        "caret-down",
        "check",
        "copy",
        "desktop",
        "eye",
        "eye-off",
        "info",
        "open-desktop",
        "pencil",
        "play",
        "plus",
        "refresh",
        "settings",
        "stop",
        "users",
        "x"
    );
    *length = bytes.len();
    bytes.as_ptr()
}

use eframe::egui::{
    Event, InputOptions, InputState, Modifiers, MouseWheelUnit, RawInput, TouchPhase, Vec2,
};

// Use the same wheel routing, line speed and smoothing as the Rust ScrollArea,
// without starting an egui context or renderer for the AppKit window.
#[derive(Default)]
struct NativeWheel {
    input: InputState,
    in_touch: bool,
}

#[no_mangle]
extern "C" fn waal_wheel_new() -> *mut NativeWheel {
    Box::into_raw(Box::default())
}

#[no_mangle]
unsafe extern "C" fn waal_wheel_free(wheel: *mut NativeWheel) {
    if !wheel.is_null() {
        drop(unsafe { Box::from_raw(wheel) });
    }
}

#[no_mangle]
unsafe extern "C" fn waal_wheel_step(
    wheel: &mut NativeWheel,
    time: f64,
    phase: u8,
    precise: bool,
    x: f32,
    y: f32,
    modifiers: u8,
    needs_frame: &mut bool,
) -> f32 {
    let mut raw = RawInput {
        time: Some(time),
        ..Default::default()
    };
    // Phase zero advances only the smoothing of previously delivered events.
    if phase != 0 {
        let phase = match phase {
            1 => {
                wheel.in_touch = true;
                TouchPhase::Start
            }
            3 => {
                wheel.in_touch = false;
                TouchPhase::End
            }
            _ => TouchPhase::Move,
        };
        raw.events.push(Event::MouseWheel {
            unit: if precise {
                MouseWheelUnit::Point
            } else {
                MouseWheelUnit::Line
            },
            delta: Vec2::new(x, y),
            modifiers: Modifiers {
                shift: modifiers & 1 != 0,
                alt: modifiers & 2 != 0,
                ctrl: modifiers & 4 != 0,
                mac_cmd: modifiers & 8 != 0,
                command: modifiers & 8 != 0,
            },
            phase,
        });
    }
    let active = wheel.input.is_scrolling();
    wheel.input =
        std::mem::take(&mut wheel.input).begin_pass(raw, active, 1.0, InputOptions::default());
    *needs_frame = !wheel.in_touch && wheel.input.is_scrolling();
    wheel.input.smooth_scroll_delta().y
}
