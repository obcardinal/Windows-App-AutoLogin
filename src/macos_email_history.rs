use eframe::egui::util::undoer::Undoer;
use std::ffi::{c_char, CString};

fn scalar_offset(text: &str, utf16_offset: usize) -> usize {
    let mut units = 0;
    text.chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= utf16_offset
        })
        .count()
}

// AppKit's default word navigation treats a dotted mail domain as one unit.
// The account TextEdit uses egui word boundaries and Unicode scalar offsets.
#[no_mangle]
unsafe extern "C" fn waal_email_cursor_boundary(
    bytes: *const u8,
    size: usize,
    utf16_offset: usize,
    forward: bool,
    word: bool,
) -> usize {
    use eframe::egui::text::CCursor;
    use eframe::egui::text_selection::text_cursor_state::{
        ccursor_next_word, ccursor_previous_word,
    };

    if size == 0 || bytes.is_null() {
        return 0;
    }
    let Ok(text) = std::str::from_utf8(unsafe { std::slice::from_raw_parts(bytes, size) }) else {
        return utf16_offset;
    };
    let index = scalar_offset(text, utf16_offset);
    let cursor = CCursor::new(index);
    let boundary = match (word, forward) {
        (true, true) => ccursor_next_word(text, cursor).index,
        (true, false) => ccursor_previous_word(text, cursor).index,
        (false, true) => index + 1,
        (false, false) => index.saturating_sub(1),
    };
    text.chars().take(boundary).map(char::len_utf16).sum()
}

#[repr(C)]
#[derive(Default)]
struct TextRange {
    location: usize,
    length: usize,
}

fn is_line_break(ch: char) -> bool {
    matches!(ch, '\r' | '\n')
}

// egui counts the first scalar, then consumes the run of the second scalar's
// kind. Work in UTF-8 bytes here, including when walking the prefix backwards.
fn line_step(mut chars: impl Iterator<Item = char>) -> usize {
    let Some(first) = chars.next() else { return 0 };
    let Some(second) = chars.next() else {
        return first.len_utf8();
    };
    first.len_utf8()
        + second.len_utf8()
        + chars
            .take_while(|ch| is_line_break(*ch) == is_line_break(second))
            .map(char::len_utf8)
            .sum::<usize>()
}

fn clicked_line(text: &str, at: usize) -> std::ops::Range<usize> {
    let previous = |end: usize| end - line_step(text[..end].chars().rev());
    let next = |start: usize| start + line_step(text[start..].chars());
    let before = text[..at].chars().next_back();
    let after = text[at..].chars().next();
    // Match egui's select_line_at, including a caret on either side of a break.
    match (before, after) {
        (None, _) => at..next(at),
        (_, None) => previous(at)..at,
        (Some(left), Some(right)) if !is_line_break(left) => {
            let end = if is_line_break(right) {
                at
            } else {
                at + right.len_utf8()
            };
            let start = previous(end);
            start..next(start)
        }
        (_, Some(right)) if !is_line_break(right) => at..next(at),
        _ => previous(at)..next(at),
    }
}

// TextKit groups dotted domains as one word and includes a trailing newline
// in paragraph selection. Use the same word and line ranges as the Rust UI.
#[no_mangle]
unsafe extern "C" fn waal_text_click_selection(
    bytes: *const u8,
    size: usize,
    utf16_offset: usize,
    select_line: bool,
) -> TextRange {
    use eframe::egui::{
        text::CCursor,
        text_selection::text_cursor_state::{
            byte_index_from_char_index, ccursor_next_word, ccursor_previous_word, find_line_start,
        },
    };
    if bytes.is_null() || size == 0 {
        return TextRange::default();
    }
    let Ok(text) = std::str::from_utf8(unsafe { std::slice::from_raw_parts(bytes, size) }) else {
        return TextRange::default();
    };
    let cursor = CCursor::new(scalar_offset(text, utf16_offset));
    if select_line {
        let range = clicked_line(text, byte_index_from_char_index(text, cursor.index));
        return TextRange {
            location: text[..range.start].encode_utf16().count(),
            length: text[range].encode_utf16().count(),
        };
    }
    let start = find_line_start(text, cursor).index;
    let start_byte = byte_index_from_char_index(text, start);
    let tail = &text[start_byte..];
    let line = &tail[..line_step(tail.chars())];
    let at = CCursor::new((cursor.index - start).min(line.chars().count()));
    let lo = byte_index_from_char_index(line, ccursor_previous_word(line, at).index);
    let hi = byte_index_from_char_index(line, ccursor_next_word(line, at).index);
    TextRange {
        location: text[..start_byte + lo].encode_utf16().count(),
        length: line[lo..hi].encode_utf16().count(),
    }
}

type EmailSelection = (String, usize, usize, bool);

#[derive(Default)]
struct EmailHistory {
    undoer: Undoer<EmailSelection>,
    last: Option<EmailSelection>,
    // Only an insertion point inside a composed glyph needs the Rust font
    // metrics. The field editor releases them when its draft closes.
    fonts: Option<eframe::egui::epaint::text::Fonts>,
}

unsafe fn cluster_layout(
    history: *mut EmailHistory,
    bytes: *const u8,
    size: usize,
    pixels_per_point: f32,
) -> Option<std::sync::Arc<eframe::egui::Galley>> {
    use eframe::egui::{epaint::text::Fonts, Color32, FontId};
    let history = unsafe { history.as_mut() }?;
    if size == 0 || bytes.is_null() || !(pixels_per_point.is_finite() && pixels_per_point > 0.0) {
        return None;
    }
    let Ok(cluster) = std::str::from_utf8(unsafe { std::slice::from_raw_parts(bytes, size) })
    else {
        return None;
    };
    let fonts = history.fonts.get_or_insert_with(|| {
        Fonts::new(
            Default::default(),
            windows_app_autologin::ui_fonts::definitions(),
        )
    });
    fonts.begin_pass(Default::default());
    Some(
        fonts
            .with_pixels_per_point(pixels_per_point)
            .layout_no_wrap(
                cluster.to_owned(),
                FontId::proportional(14.0),
                Color32::WHITE,
            ),
    )
}

#[no_mangle]
unsafe extern "C" fn waal_email_cluster_hit(
    history: *mut EmailHistory,
    bytes: *const u8,
    size: usize,
    fraction: f64,
    pixels_per_point: f32,
) -> usize {
    let Some(galley) = (unsafe { cluster_layout(history, bytes, size, pixels_per_point) }) else {
        return 0;
    };
    let Some(row) = galley.rows.first() else {
        return 0;
    };
    let index = row.char_at(row.size.x * fraction.clamp(0.0, 1.0) as f32);
    galley.text().chars().take(index).map(char::len_utf16).sum()
}

#[no_mangle]
unsafe extern "C" fn waal_email_cluster_fraction(
    history: *mut EmailHistory,
    bytes: *const u8,
    size: usize,
    index: usize,
    pixels_per_point: f32,
) -> f64 {
    use eframe::egui::text::CCursor;
    let Some(galley) = (unsafe { cluster_layout(history, bytes, size, pixels_per_point) }) else {
        return 0.0;
    };
    let end = galley.pos_from_cursor(galley.end()).min.x;
    if end > 0.0 {
        (galley.pos_from_cursor(CCursor::new(index)).min.x / end).clamp(0.0, 1.0) as f64
    } else {
        0.0
    }
}

#[no_mangle]
extern "C" fn waal_email_history_new() -> *mut EmailHistory {
    Box::into_raw(Box::default())
}

#[no_mangle]
unsafe extern "C" fn waal_email_history_free(history: *mut EmailHistory) {
    if !history.is_null() {
        drop(unsafe { Box::from_raw(history) });
    }
}

#[no_mangle]
unsafe extern "C" fn waal_email_history_free_reply(reply: *mut c_char) {
    if !reply.is_null() {
        drop(unsafe { CString::from_raw(reply) });
    }
}

// This handle is confined to one account's main-thread Email field editor.
// AppKit ranges use UTF-16 units. Undoer stores and restores that exact range.
#[no_mangle]
unsafe extern "C" fn waal_email_history_step(
    history: *mut EmailHistory,
    op: u8,
    now: f64,
    bytes: *const u8,
    size: usize,
    start: usize,
    length: usize,
    backward_selection: bool,
) -> *mut c_char {
    let Some(history) = (unsafe { history.as_mut() }) else {
        return std::ptr::null_mut();
    };
    let text = if size == 0 {
        ""
    } else if bytes.is_null() {
        return std::ptr::null_mut();
    } else if let Ok(text) = std::str::from_utf8(unsafe { std::slice::from_raw_parts(bytes, size) })
    {
        text
    } else {
        return std::ptr::null_mut();
    };
    let current = (text.to_owned(), start, length, backward_selection);
    // egui feeds the previous frame before applying input. AppKit is event
    // driven, so account for the idle time before the next edit or command.
    if let Some(previous) = &history.last {
        history.undoer.feed_state(now, previous);
    }
    history.undoer.feed_state(now, &current);
    let restored = match op {
        b'u' => history.undoer.undo(&current),
        b'r' => history.undoer.redo(&current),
        _ => None,
    };
    if let Some(restored) = restored {
        history.last = Some(restored.clone());
        return CString::new(
            serde_json::json!({
                "text": restored.0, "start": restored.1, "length": restored.2, "backward": restored.3
            })
            .to_string(),
        )
        .unwrap()
        .into_raw();
    }
    let available = match op {
        b'U' => history.undoer.has_undo(&current),
        b'R' => history.undoer.has_redo(&current),
        _ => false,
    };
    history.last = Some(current);
    if available {
        CString::new("1").unwrap().into_raw()
    } else {
        std::ptr::null_mut()
    }
}
