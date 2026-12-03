//! A managed Windows desktop can show a display name and a directory login
//! over wallpaper containing text. Keep only the index of an exact local
//! account match. The session must independently resolve to the same account.
use super::{classify, label, valid_line, visit_line, Label, Line, LockScreenObservation};
use std::{ffi::c_void, slice, str};

// PairedAccountText in the native reader, emitted only above a measured editor.
const PAIRED_ACCOUNT_TEXT: i32 = 8;

pub(super) struct FrameRead<'a> {
    usernames: &'a [&'a str],
    lines: Vec<Line>,
    pair: Vec<(Line, Option<usize>)>,
}

impl<'a> FrameRead<'a> {
    pub(super) fn new(usernames: &'a [&'a str]) -> Self {
        Self {
            usernames,
            lines: Vec::new(),
            pair: Vec::new(),
        }
    }

    pub(super) fn observation(mut self, success: bool) -> LockScreenObservation {
        use LockScreenObservation::{AccountPassword, Other, Password, Unavailable};
        if !success {
            return Unavailable;
        }
        if self.pair.is_empty() {
            return classify(&self.lines);
        }
        let [first, second] = self.pair.as_slice() else {
            return Other;
        };
        let (name, login) = if first.0.y > second.0.y {
            (first, second)
        } else {
            (second, first)
        };
        let Some(account) = login.1 else {
            return Other;
        };
        let (name, login) = (&name.0, &login.0);
        let Some(editor) = self
            .lines
            .iter()
            .find(|l| matches!(l.label, Label::EditorBounds | Label::MaskedField))
            .copied()
        else {
            return Other;
        };
        if name.label != Label::Name
            || login.label != Label::Address
            || ![name, login].into_iter().all(|l| {
                valid_line(l)
                    && l.confidence >= 0.75
                    && (l.x - editor.x).abs() <= 0.09 * editor.width
            })
            || !(0.8..=2.1).contains(&((login.y - editor.y) / editor.height))
            // At small guest scales Vision boxes for two separate baselines can
            // overlap slightly. Keep that tolerance below a tenth of the shorter row.
            || name.y - name.height * 0.5 < login.y + login.height * 0.4
            || name.height < login.height * 1.2
            || !self.lines.iter().all(valid_line)
        {
            return Other;
        }

        // A measured two-line form is read directly from the guest. The
        // remaining lines are its editor, actions and account-tile vetoes.
        // A form at the lower left can put its login in the tile crop too.
        // Discard only a duplicate over the same accurately verified glyphs.
        self.lines.retain(|line| match line.label {
            Label::TileAddress => {
                (line.x - login.x).abs() + line.width * 0.5 > login.width * 0.53
                    || (line.y - login.y).abs() > login.height * 0.2
                    || line.height > login.height * 1.5
            }
            // The action crop is wider than the editor so it can read whole
            // options. Its side margins can also contain clipped wallpaper.
            Label::Name | Label::Other | Label::SmallMark | Label::IconFragment
                if line.y < editor.y =>
            {
                (line.x - editor.x).abs() <= editor.width * 0.5
            }
            _ => true,
        });
        self.lines.push(*name);
        if classify(&self.lines) == Password {
            AccountPassword(account)
        } else {
            Other
        }
    }
}

fn directory_account(text: &str, usernames: &[&str]) -> Option<usize> {
    let (domain, upn) = text.trim().split_once('\\')?;
    if domain.is_empty()
        || !domain
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        || !upn.contains('@')
        || upn.contains('\\')
        || upn.contains(char::is_whitespace)
    {
        return None;
    }
    let mut matches = usernames
        .iter()
        .enumerate()
        .filter(|(_, username)| upn.eq_ignore_ascii_case(username.trim()));
    let (index, _) = matches.next()?;
    matches.next().is_none().then_some(index)
}

pub(super) extern "C" fn visit_account_line(
    context: *mut c_void,
    kind: i32,
    bytes: *const u8,
    len: usize,
    confidence: f32,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) {
    // The native reader invokes the callback synchronously and never retains it.
    let frame = unsafe { &mut *context.cast::<FrameRead<'_>>() };
    if kind != PAIRED_ACCOUNT_TEXT {
        visit_line(
            std::ptr::from_mut(&mut frame.lines).cast(),
            kind,
            bytes,
            len,
            confidence,
            x,
            y,
            width,
            height,
        );
        return;
    }
    let text = if bytes.is_null() {
        ""
    } else {
        str::from_utf8(unsafe { slice::from_raw_parts(bytes, len) }).unwrap_or("")
    };
    let account = directory_account(text, frame.usernames);
    let label = if account.is_some() {
        Label::Address
    } else {
        // Windows may use the directory's “Surname, Given” display format.
        label(&text.replacen(',', " ", 1))
    };
    frame.pair.push((
        Line {
            label,
            confidence,
            x,
            y,
            width,
            height,
        },
        account,
    ));
}
