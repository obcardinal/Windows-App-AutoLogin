//! Native-pixel letterboxing of a verified Windows App remote display view.
#![cfg(target_os = "macos")]

use core_foundation::base::CFRelease;
use objc2_foundation::{NSPoint, NSRect, NSSize};
use std::ffi::c_void;

#[link(name = "waal_lock_screen_capture", kind = "static")]
unsafe extern "C" {
    fn waal_guest_content_rect(image: *const c_void) -> NSRect;
    fn waal_visible_scroll_viewport(
        window: NSRect,
        scroll: NSRect,
        document: NSRect,
        horizontal_bar: NSRect,
        vertical_bar: NSRect,
    ) -> NSRect;
    fn waal_complete_scroll_viewport(
        visible: NSRect,
        scroll: NSRect,
        document: NSRect,
        canvas: NSSize,
    ) -> NSRect;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGColorSpaceCreateDeviceRGB() -> *const c_void;
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits: usize,
        stride: usize,
        space: *const c_void,
        info: u32,
    ) -> *const c_void;
    fn CGBitmapContextCreateImage(ctx: *const c_void) -> *const c_void;
}

const BLACK: [u8; 4] = [0, 0, 0, 255];
const WALLPAPER: [u8; 4] = [25, 42, 72, 255];

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

#[test]
fn background_mouse_uses_the_visible_document_on_a_scrolled_secondary_display() {
    let window = rect(-1000., 30., 800., 600.);
    let area = rect(-1000., 56., 800., 574.);
    let content = rect(-1120., -140., 1920., 1080.);
    let bottom = rect(-1000., 615., 785., 15.);
    let right = rect(-215., 56., 15., 559.);
    let absent = rect(f64::INFINITY, f64::INFINITY, 0., 0.);
    unsafe {
        assert_eq!(
            waal_visible_scroll_viewport(window, area, content, bottom, right),
            rect(-1000., 56., 785., 559.)
        );
        assert_eq!(
            waal_visible_scroll_viewport(window, area, absent, absent, absent),
            area
        );
        let small_document = rect(-800.5, 90.5, 320., 200.);
        assert_eq!(
            waal_visible_scroll_viewport(window, area, small_document, bottom, right),
            small_document
        );
        let top = rect(-1000., 56., 800., 8.);
        let left = rect(-1000., 56., 11., 574.);
        assert_eq!(
            waal_visible_scroll_viewport(window, area, content, top, left),
            rect(-989., 64., 789., 566.)
        );
    }
}

#[test]
fn recognition_requires_the_entire_guest_even_when_scrollbars_are_present() {
    let area = rect(-1000., 56., 800., 574.);
    let visible = rect(-1000., 56., 785., 559.);
    let document = rect(-980., 58., 760., 550.);
    let absent = rect(f64::INFINITY, f64::INFINITY, 0., 0.);
    unsafe {
        assert_eq!(
            waal_complete_scroll_viewport(visible, area, document, document.size),
            document
        );
        assert_eq!(
            waal_complete_scroll_viewport(area, area, absent, area.size),
            area
        );
        for (doc, canvas) in [
            (absent, area.size),
            (rect(-980., 58., 780., 550.), NSSize::new(780., 550.)),
            (rect(-1001., 56., 785., 559.), visible.size),
            (document, NSSize::new(1920., 1080.)),
        ] {
            assert!(!waal_complete_scroll_viewport(visible, area, doc, canvas)
                .origin
                .x
                .is_finite());
        }
    }
}

#[test]
fn background_mouse_requires_room_for_both_positions_inside_the_guest() {
    let window = rect(50., 40., 800., 600.);
    let area = rect(40., 68., 840., 600.);
    let absent = rect(f64::INFINITY, f64::INFINITY, 0., 0.);
    unsafe {
        assert_eq!(
            waal_visible_scroll_viewport(window, area, absent, absent, absent),
            rect(50., 68., 800., 572.)
        );
        for document in [rect(-80., 68., 100., 500.), rect(849., 68., 100., 500.)] {
            assert!(
                !waal_visible_scroll_viewport(window, area, document, absent, absent)
                    .origin
                    .x
                    .is_finite()
            );
        }
        assert!(
            !waal_visible_scroll_viewport(window, area, absent, area, absent)
                .origin
                .x
                .is_finite()
        );
    }
}

struct Fixture {
    width: usize,
    height: usize,
    pixels: Vec<[u8; 4]>,
}

impl Fixture {
    fn new(width: usize, height: usize, guest: [usize; 4]) -> Self {
        let mut f = Self {
            width,
            height,
            pixels: vec![BLACK; width * height],
        };
        f.fill(guest, WALLPAPER);
        f
    }

    fn fill(&mut self, [x, y, w, h]: [usize; 4], color: [u8; 4]) {
        for row in y..y + h {
            self.pixels[row * self.width + x..row * self.width + x + w].fill(color);
        }
    }

    fn viewport(&mut self) -> Option<[usize; 4]> {
        unsafe {
            let space = CGColorSpaceCreateDeviceRGB();
            assert!(!space.is_null());
            let ctx = CGBitmapContextCreate(
                self.pixels.as_mut_ptr().cast(),
                self.width,
                self.height,
                8,
                self.width * 4,
                space,
                0x4001,
            ); // Big-endian premultiplied RGBA.
            CFRelease(space);
            assert!(!ctx.is_null());
            let image = CGBitmapContextCreateImage(ctx);
            assert!(!image.is_null());
            let r = waal_guest_content_rect(image);
            CFRelease(image);
            CFRelease(ctx);
            if !r.origin.x.is_finite() || !r.origin.y.is_finite() {
                return None;
            }
            Some([
                r.origin.x as usize,
                r.origin.y as usize,
                r.size.width as usize,
                r.size.height as usize,
            ])
        }
    }
}

#[test]
fn recovers_centered_guest_on_both_axes_to_the_pixel() {
    for (w, h, guest) in [
        (2560, 1080, [320, 0, 1920, 1080]),
        (1280, 800, [0, 40, 1280, 720]),
        (2561, 1401, [560, 250, 1440, 900]),
        (1280, 720, [0, 0, 1280, 720]),
    ] {
        assert_eq!(Fixture::new(w, h, guest).viewport(), Some(guest));
    }
}

#[test]
fn rejects_overlays_on_padding_and_preserves_marks_inside_the_guest() {
    for mark in [[9, 677], [890, 450], [522, 7], [499, 699]] {
        let mut f = Fixture::new(900, 700, [100, 50, 700, 600]);
        f.fill([mark[0], mark[1], 1, 1], [32, 32, 32, 255]);
        assert_eq!(f.viewport(), None);
    }
    let mut f = Fixture::new(900, 700, [100, 50, 700, 600]);
    f.fill([140, 625, 75, 15], [210, 210, 210, 255]); // Guest's lower-left "Other user".
    assert_eq!(f.viewport(), Some([100, 50, 700, 600]));
}

#[test]
fn preserves_dark_backgrounds_and_rejects_an_overlay_on_a_known_bar() {
    let full = [0, 0, 900, 700];
    assert_eq!(
        Fixture::new(900, 700, [20, 0, 600, 700]).viewport(),
        Some(full)
    );
    let mut f = Fixture::new(900, 700, [100, 0, 700, 700]);
    f.fill([0, 0, 1, 1], [0, 0, 0, 0]);
    assert_eq!(f.viewport(), None);
    for fill in [BLACK, [4, 4, 4, 255]] {
        f.fill(full, fill);
        assert_eq!(f.viewport(), Some(full));
        // Sparse bright labels do not define a rectangular display boundary.
        f.fill([100, 345, 700, 10], WALLPAPER);
        f.fill([445, 50, 10, 600], WALLPAPER);
        assert_eq!(f.viewport(), Some(full));
    }
}
