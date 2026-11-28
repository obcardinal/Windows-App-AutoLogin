use icu_normalizer::ComposingNormalizerBorrowed;
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct MonogramColors {
    pub background: [u8; 3],
    pub foreground: [u8; 3],
}

const SWATCHES: [([u8; 3], [u8; 3]); 5] = [
    ([251, 234, 219], [142, 86, 48]),
    ([221, 241, 235], [43, 107, 88]),
    ([232, 238, 255], [65, 84, 155]),
    ([242, 231, 251], [122, 76, 147]),
    ([224, 240, 248], [39, 100, 130]),
];

pub fn colors_for_email(email: &str) -> MonogramColors {
    let lowercase = email.trim().to_lowercase();
    let canonical = ComposingNormalizerBorrowed::new_nfc().normalize(&lowercase);
    // This mapping is shared by all clients; keep the digest and palette order stable.
    let slot = usize::from(Sha256::digest(canonical.as_bytes())[0]) % SWATCHES.len();
    let (background, foreground) = SWATCHES[slot];
    MonogramColors {
        background,
        foreground,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monogram_color_is_stable_across_email_spellings_and_clients() {
        let blue = MonogramColors {
            background: [232, 238, 255],
            foreground: [65, 84, 155],
        };
        let lilac = MonogramColors {
            background: [242, 231, 251],
            foreground: [122, 76, 147],
        };
        assert_eq!(colors_for_email("A.Morgan@EXAMPLE.test "), blue);
        assert_eq!(colors_for_email("alex.morgan@office.test"), lilac);
        assert_eq!(colors_for_email("élise@example.test"), lilac);
        assert_eq!(colors_for_email("  E\u{301}LISE@example.test\n"), lilac);
    }
}
