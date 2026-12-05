//! Offline recognition through Vision and the same classifier used on captured windows.
use super::{visit_account_line, FrameRead, LockScreenObservation};
use core_foundation::base::CFRelease;
use objc2::{
    rc::{autoreleasepool, Retained},
    AnyThread,
};
use objc2_app_kit::NSImage;
use objc2_foundation::NSData;
use std::{ffi::c_void, ptr};

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    fn CGImageSourceCreateWithData(data: *const c_void, options: *const c_void) -> *const c_void;
    fn CGImageSourceCreateImageAtIndex(
        source: *const c_void,
        index: usize,
        options: *const c_void,
    ) -> *const c_void;
}

unsafe extern "C" {
    fn CGImageGetWidth(image: *const c_void) -> usize;
    fn CGImageGetHeight(image: *const c_void) -> usize;
    fn waal_recognize_lock_frame(
        image: *const c_void,
        visitor: extern "C" fn(*mut c_void, i32, *const u8, usize, f32, f64, f64, f64, f64),
        context: *mut c_void,
    ) -> bool;
}

fn observe_frame(
    width: usize,
    height: usize,
    editor_width: usize,
    placeholder: &str,
    instruction: Option<(&str, usize, usize, usize)>,
    tile_caption: Option<&str>,
) -> LockScreenObservation {
    observe_editor(
        width,
        height,
        editor_width,
        placeholder,
        instruction,
        tile_caption,
        "#3173d0",
    )
}

fn observe_editor(
    width: usize,
    height: usize,
    editor_width: usize,
    placeholder: &str,
    instruction: Option<(&str, usize, usize, usize)>,
    tile_caption: Option<&str>,
    underline: &str,
) -> LockScreenObservation {
    read_editor(
        (width, height),
        editor_width,
        placeholder,
        underline,
        GuestCaptions {
            instruction,
            tile_caption,
            ..Default::default()
        },
        &[],
    )
}

#[derive(Default)]
struct GuestCaptions<'a> {
    instruction: Option<(&'a str, usize, usize, usize)>,
    tile_caption: Option<&'a str>,
    qualified_user: Option<&'a str>,
    editor_position: Option<(usize, usize)>,
    system_controls: SystemControls,
    masked: bool,
    corner_wallpaper: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, Default)]
enum SystemControls {
    #[default]
    Both,
    Neither,
    AccessibilityOnly,
    PowerOnly,
    Circles,
    CircleAndPower,
    AccessibilityAndCircle,
    LanguageAndAccessibility(&'static str),
    LanguageOnly,
    LanguageAndCircle,
    AccessibilityAtRight,
    LanguageAboveAccessibility,
    AccessibilityAndLanguage,
    Swapped,
    UpperRight,
}

impl SystemControls {
    fn svg(self, width: usize, height: usize, scale: f64) -> String {
        // Independent drawings of the outlined accessibility figure and the
        // open-ring power button. Both keep Windows' guest DPI on window resize.
        const ACCESSIBILITY: &str = r#"<circle cy="-5.7" r="2.05"/>
            <path d="M-1.6 -3.4 L-5.3 -5.0 Q-6.5 -5.7 -7 -4.5 Q-7.5 -3.5 -6 -2.7
                     L-2.6 -1.1 V1.4 L-4.5 6.1 Q-5.0 7.5 -3.8 7.9 Q-2.7 8.3 -2 6.9
                     L0 2.8 L2 6.9 Q2.7 8.3 3.8 7.9 Q5.0 7.5 4.5 6.1 L2.6 1.4 V-1.1
                     L6 -2.7 Q7.5 -3.5 7 -4.5 Q6.5 -5.7 5.3 -5.0 L1.6 -3.4 Z"/>"#;
        const POWER: &str = r#"<path d="M0 -7.9 V-1.1 M-3.8 -5.6 A7.45 7.45 0 1 0 3.8 -5.6"/>"#;
        const CIRCLE: &str = r#"<circle r="7.5"/>"#;
        let label = match self {
            Self::LanguageAndAccessibility(label) => label,
            _ => "ENG",
        };
        let language = format!(
            r##"<text y="4.3" text-anchor="middle" font-family="Helvetica"
            font-size="12" font-weight="600" fill="#f6f6f6" stroke="none">{label}</text>"##
        );

        let (left, right) = match self {
            Self::Both | Self::UpperRight => (ACCESSIBILITY, POWER),
            Self::Neither => return String::new(),
            Self::AccessibilityOnly => (ACCESSIBILITY, ""),
            Self::PowerOnly => ("", POWER),
            Self::Circles => (CIRCLE, CIRCLE),
            Self::CircleAndPower => (CIRCLE, POWER),
            Self::AccessibilityAndCircle => (ACCESSIBILITY, CIRCLE),
            Self::LanguageAndAccessibility(_) | Self::LanguageAboveAccessibility => {
                (language.as_str(), ACCESSIBILITY)
            }
            Self::LanguageOnly => (language.as_str(), ""),
            Self::AccessibilityAtRight => ("", ACCESSIBILITY),
            Self::LanguageAndCircle => (language.as_str(), CIRCLE),
            Self::AccessibilityAndLanguage => (ACCESSIBILITY, language.as_str()),
            Self::Swapped => (POWER, ACCESSIBILITY),
        };
        let left_y = if matches!(self, Self::LanguageAboveAccessibility) {
            -22
        } else {
            0
        };
        let x = width as f64 - 94. * scale;
        let y = if matches!(self, Self::UpperRight) {
            42. * scale
        } else {
            height as f64 - 42. * scale
        };
        format!(
            r##"<g transform="translate({x} {y}) scale({scale})" fill="none" stroke="#f6f6f6"
                 stroke-width="1.1" stroke-linecap="round" stroke-linejoin="round">
                 <g transform="translate(0 {left_y})">{left}</g><g transform="translate(49 0)">{right}</g>
               </g>"##
        )
    }
}

fn read_editor(
    (width, height): (usize, usize),
    editor_width: usize,
    placeholder: &str,
    underline: &str,
    captions: GuestCaptions<'_>,
    accounts: &[&str],
) -> LockScreenObservation {
    // Window and editor sizes vary independently, as they do when resizing the RDP client.
    let (center, top) = captions.editor_position.map_or_else(
        || (width as f64 / 2., (height as f64 * 0.56).round()),
        |(x, y)| (x as f64, y as f64),
    );
    let (extra_text, instruction_x, instruction_y, instruction_size) = captions
        .instruction
        .unwrap_or(("", width / 2, height / 5, 28));
    let scale = editor_width as f64 / 300.;
    let name_size = 36_f64.max(18. / scale);
    let password_size = 15_f64.max(9. / scale);
    let tile = captions.tile_caption.map_or_else(String::new, |caption| {
        let tile_x = 38. * scale;
        let tile_y = height as f64 - 85. * scale;
        format!(
            r#"<g transform="translate({tile_x} {tile_y}) scale({scale})">
                <text font-size="18">Morgan Lane</text>
                <text y="23" font-size="16">{caption}</text>
            </g>"#
        )
    });
    let (wallpaper, account) = if let Some(qualified_user) = captions.qualified_user {
        // Decorative captions stay on the periphery, with distinct edges and
        // tones crossing behind the centered account and password controls.
        let wallpaper = format!(
            r##"<g transform="scale({width} {height})">
                 <path fill="#5f6556" d="M0 .08 Q.33 .23 .56 .02 T1 .12 V1 H0Z"/>
                 <path fill="#414b4a" d="M0 .21 Q.2 .58 .43 .38 T1 .29 V1 H0Z"/>
                 <path fill="#565b52" d="M0 .69 Q.25 .32 .54 .48 T1 .34 V1 H0Z"/>
                 <path fill="#353d43" d="M0 .82 Q.23 .48 .44 .54 T1 .43 V1 H0Z"/>
                 <path fill="#49534d" d="M0 .9 Q.15 .63 .49 .70 T1 .57 V1 H0Z"/>
               </g>
               <g font-family="Helvetica" fill="#dedfda">
                 <g transform="translate({left} {upper})"><text font-size="28">Northern Range</text>
                   <text y="34" font-size="19">Along the ridge trail</text></g>
                 <g transform="translate({right} {lower})" text-anchor="end"><text font-size="26">Mountain Atlas</text>
                   <text y="32" font-size="18">Winter edition</text></g>
               </g>"##,
            left = width * 6 / 100,
            upper = height * 27 / 100,
            right = width * 94 / 100,
            lower = height * 55 / 100,
        );
        let account = format!(
            r#"<text y="-52" text-anchor="middle" font-size="32">Lee, Rowan</text>
               <text y="-25" text-anchor="middle" font-size="15" font-family="Menlo">{qualified_user}</text>"#
        );
        (wallpaper, account)
    } else {
        (
            String::new(),
            format!(
                r#"<text y="-40" text-anchor="middle" font-size="{name_size}">Example Person</text>"#
            ),
        )
    };
    let input = if captions.masked {
        // A masked Windows field shows password dots and its reveal button.
        String::from(
            r##"<g fill="#e5e6e8">
            <circle cx="-137" cy="18" r="3.1"/><circle cx="-128" cy="18" r="3.1"/>
            <circle cx="-119" cy="18" r="3.1"/>
            <ellipse cx="99.5" cy="18" rx="6.3" ry="3.9" fill="none" stroke="#e5e6e8" stroke-width="1.3"/>
            <circle cx="99.5" cy="18" r="1.35"/></g>"##,
        )
    } else {
        format!(r#"<text x="-138" y="23" font-size="{password_size}">{placeholder}</text>"#)
    };
    let system_controls = captions.system_controls.svg(width, height, scale);
    let corner_wallpaper = captions.corner_wallpaper.unwrap_or_default();
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}">
          <rect width="100%" height="100%" fill="#263452"/>
          {wallpaper}
          <g font-family="Helvetica" fill="#eeeeee">
            <text x="{instruction_x}" y="{instruction_y}" text-anchor="middle" font-size="{instruction_size}">{extra_text}</text>
            {tile}
            <g transform="translate({center} {top}) scale({scale})">
              {account}
              <rect x="-150" y="0" width="300" height="35" fill="#181d32"/>
              <rect x="-150" y="33" width="300" height="2" fill="{underline}"/>
              {input}
              <path d="M 126 18 H 138 M 132 12 L 138 18 L 132 24" fill="none"
                    stroke="#e5e6e8" stroke-width="2"/>
            </g>
          </g>
          {corner_wallpaper}
          {system_controls}
        </svg>"##
    );

    read_svg(&svg, width, height, accounts)
}

fn read_svg(svg: &str, width: usize, height: usize, accounts: &[&str]) -> LockScreenObservation {
    // An NSImage's default screen representation may use the host display's scale.
    // Its TIFF representation rasterizes these SVG dimensions at one pixel per point.
    autoreleasepool(|_| {
        let vector = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(svg.as_bytes()))
            .expect("synthetic SVG");
        let tiff = vector.TIFFRepresentation().expect("synthetic bitmap");
        let mut frame = FrameRead::new(accounts);
        // NSData is toll-free bridged to CFData. ImageIO retains it for the source's lifetime.
        let success = unsafe {
            let source = CGImageSourceCreateWithData(Retained::as_ptr(&tiff).cast(), ptr::null());
            assert!(!source.is_null());
            let image = CGImageSourceCreateImageAtIndex(source, 0, ptr::null());
            CFRelease(source);
            assert!(!image.is_null());
            assert_eq!(
                (CGImageGetWidth(image), CGImageGetHeight(image)),
                (width, height)
            );
            let success = waal_recognize_lock_frame(
                image,
                visit_account_line,
                ptr::from_mut(&mut frame).cast(),
            );
            CFRelease(image);
            success
        };
        assert!(
            success,
            "could not process the synthetic {width}×{height} frame"
        );
        frame.observation(success)
    })
}

#[test]
fn recognizes_a_qualified_account_caption_on_wallpaper_at_different_guest_scales() {
    let accounts = ["robin.lee@example.test", "rowan.lee@example.test"];
    for (width, height, editor, underline) in [
        (1366, 768, 300, "#3173d0"),
        (2560, 1440, 600, "#767676"),
        (2880, 1800, 510, "#767676"),
    ] {
        assert_eq!(
            read_editor(
                (width, height),
                editor,
                "Password",
                underline,
                GuestCaptions {
                    qualified_user: Some(r"LAB\rowan.lee@example.test"),
                    ..Default::default()
                },
                &accounts,
            ),
            LockScreenObservation::AccountPassword(1),
            "{width}×{height}, editor {editor}px"
        );
    }
}

#[test]
fn rejects_a_wrong_qualified_user_and_competing_sign_in_controls() {
    let expected = ["rowan.lee@example.test"];
    for (qualified_user, placeholder, tile, instruction) in [
        (r"LAB\rowan.lee@example.net", "Password", None, None),
        (
            r"LAB\rowan.lee@example.test",
            "Password",
            Some("Other user"),
            None,
        ),
        (
            r"LAB\rowan.lee@example.test",
            "Password",
            None,
            Some(("Sign-in options", 683, 518, 18)),
        ),
        (
            r"LAB\rowan.lee@example.test",
            "Password",
            None,
            Some(("second@example.test", 683, 518, 18)),
        ),
        (r"LAB\rowan.lee@example.test", "PIN", None, None),
    ] {
        assert_eq!(
            read_editor(
                (1366, 768),
                300,
                placeholder,
                "#3173d0",
                GuestCaptions {
                    qualified_user: Some(qualified_user),
                    tile_caption: tile,
                    instruction,
                    ..Default::default()
                },
                &expected,
            ),
            LockScreenObservation::Other,
            "{qualified_user:?}, {placeholder:?}, {tile:?}, {instruction:?}"
        );
    }
}

#[test]
fn directory_login_uses_the_form_even_when_the_wallpaper_mentions_sign_in() {
    let accounts = ["robin.lee@example.test", "rowan.lee@example.test"];
    for (width, height, editor, underline, text, x, y) in [
        (1366, 768, 300, "#3173d0", "Sign-in options", 1093, 154),
        (
            2560,
            1440,
            600,
            "#767676",
            "https://help.example.test",
            2048,
            288,
        ),
        (2560, 1440, 600, "#767676", "Password", 2048, 288),
        // The extra word is inside the search band but has no editor around it.
        (1366, 768, 300, "#767676", "Password", 273, 384),
    ] {
        assert_eq!(
            read_editor(
                (width, height),
                editor,
                "Password",
                underline,
                GuestCaptions {
                    instruction: Some((text, x, y, 28)),
                    qualified_user: Some(r"LAB\rowan.lee@example.test"),
                    ..Default::default()
                },
                &accounts,
            ),
            LockScreenObservation::AccountPassword(1),
            "{width}×{height}, wallpaper {text:?}"
        );
    }
}

#[test]
fn directory_login_rejects_duplicate_usernames_even_when_case_differs() {
    assert_eq!(
        read_editor(
            (1366, 768),
            300,
            "Password",
            "#3173d0",
            GuestCaptions {
                qualified_user: Some(r"LAB\rowan.lee@example.test"),
                ..Default::default()
            },
            &["rowan.lee@example.test", " ROWAN.LEE@example.test "],
        ),
        LockScreenObservation::Other,
    );
}

#[test]
fn directory_login_follows_the_form_across_portrait_and_landscape_windows() {
    let accounts = ["robin.lee@example.test", "rowan.lee@example.test"];
    for (width, height, x, y, underline) in [
        (1920, 1080, 440, 240, "#3173d0"),
        (1920, 1080, 1470, 850, "#767676"),
        (900, 1440, 660, 300, "#3173d0"),
        (900, 1440, 250, 1160, "#767676"),
    ] {
        assert_eq!(
            read_editor(
                (width, height),
                300,
                "Password",
                underline,
                GuestCaptions {
                    editor_position: Some((x, y)),
                    qualified_user: Some(r"LAB\rowan.lee@example.test"),
                    ..Default::default()
                },
                &accounts,
            ),
            LockScreenObservation::AccountPassword(1),
            "{width}×{height}, editor at ({x}, {y})"
        );
    }
}

#[test]
fn directory_login_can_share_the_corner_with_windows_account_tiles() {
    for (tile, expected) in [
        (None, LockScreenObservation::AccountPassword(0)),
        (
            Some(("Other user", 57, 950, 14)),
            LockScreenObservation::Other,
        ),
    ] {
        assert_eq!(
            read_editor(
                (1600, 1080),
                300,
                "Password",
                "#3173d0",
                GuestCaptions {
                    editor_position: Some((225, 1015)),
                    qualified_user: Some(r"LAB\rowan.lee@example.test"),
                    instruction: tile,
                    ..Default::default()
                },
                &["rowan.lee@example.test"],
            ),
            expected,
            "corner tile {tile:?}"
        );
    }
}

#[test]
fn a_single_name_can_move_with_its_measured_password_editor() {
    for (width, height, x, y, underline) in [
        (1440, 900, 325, 280, "#3173d0"),
        (900, 1440, 640, 1000, "#767676"),
    ] {
        assert_eq!(
            read_editor(
                (width, height),
                300,
                "Password",
                underline,
                GuestCaptions {
                    editor_position: Some((x, y)),
                    ..Default::default()
                },
                &[],
            ),
            LockScreenObservation::Password,
            "{width}×{height}, editor at ({x}, {y})"
        );
    }

    // Same off-center text positions as the neutral editor, without its outline.
    let icons = SystemControls::Both.svg(900, 1440, 1.);
    let text_only = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="900" height="1440">
      <rect width="100%" height="100%" fill="#263452"/>
      <g transform="translate(640 1000)" font-family="Helvetica" fill="#eee">
        <text y="-40" text-anchor="middle" font-size="36">Example Person</text>
        <text x="-138" y="23" font-size="15">Password</text>
      </g>
      {icons}
    </svg>"##
    );
    assert_eq!(
        read_svg(&text_only, 900, 1440, &[]),
        LockScreenObservation::Other
    );
}

#[test]
fn relocated_directory_form_still_rejects_other_accounts_and_sign_in_methods() {
    for (login, placeholder, action) in [
        (r"LAB\robin.lee@example.test", "Password", None),
        (r"LAB\rowan.lee@example.test", "PIN", None),
        (
            r"LAB\rowan.lee@example.test",
            "Password",
            Some(("Sign-in options", 1470, 938, 18)),
        ),
    ] {
        assert_eq!(
            read_editor(
                (1920, 1080),
                300,
                placeholder,
                "#767676",
                GuestCaptions {
                    editor_position: Some((1470, 850)),
                    qualified_user: Some(login),
                    instruction: action,
                    ..Default::default()
                },
                &["rowan.lee@example.test"],
            ),
            LockScreenObservation::Other,
            "login={login:?}, placeholder={placeholder:?}, action={action:?}"
        );
    }
}

#[test]
fn bottom_right_controls_alone_do_not_identify_a_locked_account() {
    for controls in [
        SystemControls::Both,
        SystemControls::LanguageAndAccessibility("УКР"),
    ] {
        let icons = controls.svg(1366, 768, 1.);
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="1366" height="768">
                <rect width="100%" height="100%" fill="#263452"/>
                {icons}
            </svg>"##
        );
        assert_eq!(
            read_svg(&svg, 1366, 768, &["rowan.lee@example.test"]),
            LockScreenObservation::Other,
            "{controls:?}"
        );
    }
}

#[test]
fn directory_password_form_requires_the_windows_system_controls() {
    use LockScreenObservation::{AccountPassword, Other};
    use SystemControls::*;
    for (controls, expected) in [
        (Both, AccountPassword(0)),
        (Neither, Other),
        (AccessibilityOnly, Other),
        (PowerOnly, Other),
        (Circles, Other),
        (CircleAndPower, Other),
        (AccessibilityAndCircle, Other),
        (Swapped, Other),
        (UpperRight, Other),
    ] {
        assert_eq!(
            read_editor(
                (1366, 768),
                300,
                "Password",
                "#3173d0",
                GuestCaptions {
                    qualified_user: Some(r"LAB\rowan.lee@example.test"),
                    system_controls: controls,
                    ..Default::default()
                },
                &["rowan.lee@example.test"],
            ),
            expected,
            "system controls: {controls:?}"
        );
    }
}

#[test]
fn language_and_accessibility_identify_the_corner_when_power_is_hidden() {
    use LockScreenObservation::{Other, Password};
    use SystemControls::*;
    let read = |size, editor, controls, placeholder, tile| {
        read_editor(
            size,
            editor,
            placeholder,
            "#3173d0",
            GuestCaptions {
                system_controls: controls,
                tile_caption: Some(tile),
                ..Default::default()
            },
            &[],
        )
    };
    for (width, height, editor) in [(3600, 2260, 585), (1366, 768, 300), (900, 1440, 300)] {
        assert_eq!(
            read(
                (width, height),
                editor,
                LanguageAndAccessibility("ENG"),
                "Password",
                "Work account"
            ),
            Password,
            "{width}×{height}, {editor}px editor"
        );
    }
    for (controls, placeholder, tile) in [
        (LanguageOnly, "Password", "Work account"),
        (LanguageAndCircle, "Password", "Work account"),
        (LanguageAboveAccessibility, "Password", "Work account"),
        (AccessibilityAndLanguage, "Password", "Work account"),
        (AccessibilityAtRight, "Password", "Work account"),
        (LanguageAndAccessibility("YES"), "Password", "Work account"),
        (LanguageAndAccessibility("PIN"), "Password", "Work account"),
        (LanguageAndAccessibility("XYZ"), "Password", "Work account"),
        (LanguageAndAccessibility("ENG"), "PIN", "Work account"),
        (LanguageAndAccessibility("ENG"), "Password", "Other user"),
    ] {
        assert_eq!(
            read((1366, 768), 300, controls, placeholder, tile),
            Other,
            "{controls:?}, {placeholder:?}, {tile:?}"
        );
    }
}

#[test]
fn localized_layout_badges_identify_a_password_form_with_accessibility() {
    for label in [
        "DEU", "FRA", "POL", "ESP", "EST", "ISL", "CYM", "РУС", "УКР", "МОН",
    ] {
        assert_eq!(
            read_editor(
                (1366, 768),
                300,
                "Password",
                "#3173d0",
                GuestCaptions {
                    system_controls: SystemControls::LanguageAndAccessibility(label),
                    ..Default::default()
                },
                &[],
            ),
            LockScreenObservation::Password,
            "{label}"
        );
    }
}

#[test]
fn speckled_wallpaper_does_not_substitute_for_the_windows_controls() {
    use std::fmt::Write;
    // At 200% Windows DPI this patch covers both control locations. Use a
    // fixed seed so every frame has exactly the same bright one-pixel flecks.
    let (width, height) = (2560, 1440);
    let mut dots = String::new();
    let mut seed = 42u32;
    for y in 0..160 {
        for x in 0..280 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            if (seed >> 16) % 100 < 11 {
                write!(dots, "M{x} {y}h1v1h-1z").unwrap();
            }
        }
    }
    let corner = format!(
        r##"<g transform="translate({} {})"><rect width="280" height="160" fill="#353535"/>
          <path fill="#e6e6e6" d="{dots}"/></g>"##,
        width - 280,
        height - 160
    );
    for (controls, expected) in [
        (
            SystemControls::Both,
            LockScreenObservation::AccountPassword(0),
        ),
        (SystemControls::Neither, LockScreenObservation::Other),
    ] {
        assert_eq!(
            read_editor(
                (width, height),
                600,
                "Password",
                "#3173d0",
                GuestCaptions {
                    qualified_user: Some(r"LAB\rowan.lee@example.test"),
                    system_controls: controls,
                    corner_wallpaper: Some(&corner),
                    ..Default::default()
                },
                &["rowan.lee@example.test"],
            ),
            expected,
            "speckled wallpaper with {controls:?}"
        );
    }
}

#[test]
fn classic_password_and_masked_forms_require_the_same_system_controls() {
    use LockScreenObservation::{Other, Password};
    use SystemControls::{Both, Neither};
    for (underline, masked, controls, expected) in [
        ("#3173d0", false, Neither, Other),
        ("#767676", false, Neither, Other),
        ("#3173d0", true, Both, Password),
        ("#3173d0", true, Neither, Other),
    ] {
        assert_eq!(
            read_editor(
                (1920, 1080),
                450,
                "Password",
                underline,
                GuestCaptions {
                    masked,
                    system_controls: controls,
                    ..Default::default()
                },
                &[],
            ),
            expected,
            "underline={underline}, masked={masked}, controls={controls:?}"
        );
    }
}

#[test]
fn reads_the_centered_editor_as_the_window_and_guest_scale_change() {
    // The overview alone can misread the 1366-wide fixture as "Pa8sword" and
    // omit the placeholder altogether on the 4K fixture.
    for (width, height, field) in [
        (704, 420, 220),
        (1366, 768, 300),
        (1920, 1080, 450),
        (3840, 2160, 330),
    ] {
        assert_eq!(
            observe_frame(width, height, field, "Password", None, None),
            LockScreenObservation::Password,
            "window {width}×{height}, editor {field}px"
        );
    }
}

#[test]
fn rejects_a_pin_a_lookalike_and_unrelated_guest_instructions() {
    for (placeholder, extra) in [
        ("PIN", ""),
        ("Kassword", ""),
        ("Kennwort", ""),
        ("Password", "Please enter a verification code"),
        ("Password", "Network maintenance"),
    ] {
        assert_eq!(
            observe_frame(
                1920,
                1080,
                340,
                placeholder,
                Some((extra, 960, 216, 28)),
                None
            ),
            LockScreenObservation::Other,
            "placeholder {placeholder:?}, extra text {extra:?}"
        );
    }
    // At low guest DPI a misspelling can trigger one more OCR pass. Only
    // the complete word Password can identify this type of editor.
    for placeholder in ["Pasword", "Pasiword", "PIN"] {
        assert_eq!(
            observe_frame(720, 452, 120, placeholder, None, Some("Work account")),
            LockScreenObservation::Other,
            "small editor containing {placeholder:?}"
        );
    }
}

#[test]
fn checks_account_tiles_at_small_and_five_k_window_sizes() {
    use LockScreenObservation::{Other, Password};
    let mut mismatches = Vec::new();
    // Both scales are guest settings. Tile captions and controls keep their
    // pixel sizes on the guest as the host window changes around them.
    for (width, height, field) in [(800, 600, 369), (5120, 2880, 295)] {
        for (caption, expected) in [
            ("Work account", Password),
            ("PIN", Other),
            ("Other user", Other),
        ] {
            let result = observe_frame(width, height, field, "Password", None, Some(caption));
            if result != expected {
                mismatches.push((width, height, caption, result, expected));
            }
        }
    }
    assert!(
        mismatches.is_empty(),
        "Account tile mismatches: {mismatches:?}"
    );
}

#[test]
fn recognizes_guest_instructions_crossing_an_overview_tile_boundary() {
    use LockScreenObservation::{Other, Password};
    let (width, height, editor) = (5120, 1440, 295);
    // The account stays in the middle tile. Put the unrelated instructions
    // halfway across the boundary between the first and second tiles.
    assert_eq!(
        observe_frame(width, height, editor, "Password", None, None),
        Password
    );
    assert_eq!(
        observe_frame(
            width,
            height,
            editor,
            "Password",
            Some(("Network maintenance", width / 3, height / 5, 28)),
            None
        ),
        Other
    );
}

#[test]
fn compressed_other_user_captions_veto_a_small_password_editor() {
    use LockScreenObservation::{Other, Password};
    for (tile, below, expected) in [
        ("Work account", None, Password),
        ("Other user", None, Other),
        ("Work account", Some(("Other user", 550, 388, 8)), Other),
    ] {
        assert_eq!(
            observe_frame(1100, 619, 130, "Password", below, Some(tile)),
            expected,
            "tile {tile:?}, below editor {below:?}"
        );
    }
}

#[test]
fn unfocused_editor_requires_exact_password_and_rejects_competing_labels() {
    use LockScreenObservation::{Other, Password};
    for (w, h, ew, underline) in [
        (1366, 768, 300, "#767676"),
        (3800, 1236, 580, "none"),
        (850, 1011, 300, "#767676"),
        (5120, 2880, 295, "none"),
        (1100, 619, 130, "none"),
    ] {
        assert_eq!(
            observe_editor(w, h, ew, "Password", None, Some("Work account"), underline),
            Password,
            "unfocused {w}x{h} editor {ew}"
        );
    }
    for (placeholder, tile, extra) in [
        ("Kassword", "Work account", None),
        ("PIN", "Work account", None),
        ("Password", "Other user", None),
        ("Password", "Work account", Some(("Password", 280, 90, 22))),
        (
            "Password",
            "Work account",
            Some(("Sign-in options", 540, 440, 18)),
        ),
    ] {
        assert_eq!(
            observe_editor(1366, 768, 300, placeholder, extra, Some(tile), "none"),
            Other,
            "unfocused {placeholder:?}, tile {tile:?}, extra {extra:?}"
        );
    }
    // The native reading band contains another sign-in method only a few
    // guest pixels high. A readable Password on the same frame must lose.
    for (x, y) in [(2355, 1636), (2480, 1602)] {
        assert_eq!(
            observe_editor(
                5120,
                2880,
                295,
                "Password",
                Some(("PIN", x, y, 14)),
                None,
                "none"
            ),
            Other
        );
    }
}
