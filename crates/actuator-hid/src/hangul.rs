use crate::keymap::{KEY_HANGUL, MOD_RALT, char_to_hid};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyboardLayout {
    Ascii,
    Korean2Bulsik,
}

impl KeyboardLayout {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ascii" => Ok(Self::Ascii),
            "korean_2bulsik" | "2bulsik" | "ko_2bulsik" => Ok(Self::Korean2Bulsik),
            other => Err(format!("Unsupported keyboard layout: {other}")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ascii => "ascii",
            Self::Korean2Bulsik => "korean_2bulsik",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImeToggle {
    None,
    RightAlt,
    HangulKey,
}

impl ImeToggle {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "none" => Ok(Self::None),
            "right_alt" | "ralt" => Ok(Self::RightAlt),
            "hangul" | "hangul_key" => Ok(Self::HangulKey),
            other => Err(format!("Unsupported ime_toggle: {other}")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::RightAlt => "right_alt",
            Self::HangulKey => "hangul",
        }
    }

    fn stroke(self) -> Option<KeyStroke> {
        match self {
            Self::None => None,
            Self::RightAlt => Some(KeyStroke {
                modifier: MOD_RALT,
                key_code: 0,
                post_delay_ms: 80,
            }),
            Self::HangulKey => Some(KeyStroke {
                modifier: 0,
                key_code: KEY_HANGUL,
                post_delay_ms: 80,
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InitialIme {
    English,
    Korean,
}

impl InitialIme {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "english" | "en" => Ok(Self::English),
            "korean" | "ko" => Ok(Self::Korean),
            other => Err(format!("Unsupported initial_ime: {other}")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::English => "english",
            Self::Korean => "korean",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyStroke {
    pub modifier: u8,
    pub key_code: u8,
    pub post_delay_ms: u64,
}

const CHOSEONG_KEYS: [&str; 19] = [
    "r", "R", "s", "e", "E", "f", "a", "q", "Q", "t", "T", "d", "w", "W", "c", "z", "x", "v", "g",
];

const JUNGSEONG_KEYS: [&str; 21] = [
    "k", "o", "i", "O", "j", "p", "u", "P", "h", "hk", "ho", "hl", "y", "n", "nj", "np", "nl", "b",
    "m", "ml", "l",
];

const JONGSEONG_KEYS: [&str; 28] = [
    "", "r", "R", "rt", "s", "sw", "sg", "e", "f", "fr", "fa", "fq", "ft", "fx", "fv", "fg", "a",
    "q", "qt", "t", "T", "d", "w", "c", "z", "x", "v", "g",
];

const COMPAT_CONSONANT_KEYS: [&str; 30] = [
    "r", "R", "rt", "s", "sw", "sg", "e", "E", "f", "fr", "fa", "fq", "ft", "fx", "fv", "fg", "a",
    "q", "Q", "qt", "t", "T", "d", "w", "W", "c", "z", "x", "v", "g",
];

fn decompose_hangul_to_keys(ch: char) -> Option<String> {
    let code = ch as u32;
    if (0xAC00..=0xD7A3).contains(&code) {
        let s = (code - 0xAC00) as usize;
        let cho = s / (21 * 28);
        let jung = (s % (21 * 28)) / 28;
        let jong = s % 28;
        let mut out = String::with_capacity(6);
        out.push_str(CHOSEONG_KEYS[cho]);
        out.push_str(JUNGSEONG_KEYS[jung]);
        out.push_str(JONGSEONG_KEYS[jong]);
        return Some(out);
    }
    if (0x3131..=0x314E).contains(&code) {
        return Some(COMPAT_CONSONANT_KEYS[(code - 0x3131) as usize].to_string());
    }
    if (0x314F..=0x3163).contains(&code) {
        return Some(JUNGSEONG_KEYS[(code - 0x314F) as usize].to_string());
    }
    None
}

fn push_ascii_strokes(out: &mut Vec<KeyStroke>, ascii: &str) -> Result<(), String> {
    for ch in ascii.chars() {
        let (modifier, key_code) =
            char_to_hid(ch).ok_or_else(|| format!("Unsupported character for USB HID typing"))?;
        out.push(KeyStroke {
            modifier,
            key_code,
            post_delay_ms: 0,
        });
    }
    Ok(())
}

/// Encode text into validated USB HID keystrokes before transmitting anything.
pub fn encode_text(
    text: &str,
    layout: KeyboardLayout,
    ime_toggle: ImeToggle,
    initial_ime: InitialIme,
) -> Result<Vec<KeyStroke>, String> {
    if text.is_empty() {
        return Err("Text must not be empty".into());
    }
    match layout {
        KeyboardLayout::Ascii => {
            if text.chars().any(|ch| char_to_hid(ch).is_none()) {
                return Err("Unsupported text: only US keyboard characters are supported".into());
            }
            let mut out = Vec::with_capacity(text.chars().count());
            push_ascii_strokes(&mut out, text)?;
            Ok(out)
        }
        KeyboardLayout::Korean2Bulsik => {
            let initial_korean = initial_ime == InitialIme::Korean;
            let mut current_korean = initial_korean;
            let mut out = Vec::with_capacity(text.chars().count() * 3);

            for ch in text.chars() {
                if let Some(jamo_keys) = decompose_hangul_to_keys(ch) {
                    if !current_korean {
                        if let Some(toggle) = ime_toggle.stroke() {
                            out.push(toggle);
                            current_korean = true;
                        }
                    }
                    push_ascii_strokes(&mut out, &jamo_keys)?;
                } else if ch.is_ascii_alphabetic() {
                    if ime_toggle == ImeToggle::None {
                        return Err(
                            "Unsupported mixed ASCII letters in korean_2bulsik when ime_toggle=none"
                                .into(),
                        );
                    }
                    if current_korean {
                        let toggle = ime_toggle.stroke().unwrap();
                        out.push(toggle);
                        current_korean = false;
                    }
                    push_ascii_strokes(&mut out, &ch.to_string())?;
                } else if let Some((modifier, key_code)) = char_to_hid(ch) {
                    // Digits, spaces, punctuation, Enter, and Tab are IME-neutral.
                    out.push(KeyStroke {
                        modifier,
                        key_code,
                        post_delay_ms: 0,
                    });
                } else {
                    return Err(
                        "Unsupported text: only Korean 2-bulsik and US keyboard characters are supported"
                            .into(),
                    );
                }
            }

            if current_korean != initial_korean {
                if let Some(toggle) = ime_toggle.stroke() {
                    out.push(toggle);
                }
            }

            Ok(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::{MOD_NONE, MOD_SHIFT, key_char};

    fn strokes_to_us_chars(strokes: &[KeyStroke]) -> Vec<char> {
        strokes
            .iter()
            .filter_map(|s| {
                for ch in ('a'..='z').chain('0'..='9').chain([' ']) {
                    if char_to_hid(ch) == Some((s.modifier, s.key_code)) {
                        return Some(ch);
                    }
                }
                for ch in 'A'..='Z' {
                    if char_to_hid(ch) == Some((s.modifier, s.key_code)) {
                        return Some(ch);
                    }
                }
                None
            })
            .collect()
    }

    #[test]
    fn encodes_korean_2bulsik_syllables_and_jamo() {
        let s = encode_text(
            "안녕하세요",
            KeyboardLayout::Korean2Bulsik,
            ImeToggle::None,
            InitialIme::Korean,
        )
        .unwrap();
        let typed: String = strokes_to_us_chars(&s).into_iter().collect();
        assert_eq!(typed, "dkssudgktpdy");

        let complex = encode_text(
            "닭값 괜찮아요",
            KeyboardLayout::Korean2Bulsik,
            ImeToggle::None,
            InitialIme::Korean,
        )
        .unwrap();
        let typed_complex: String = strokes_to_us_chars(&complex).into_iter().collect();
        assert_eq!(typed_complex, "ekfrrkqt rhoscksgdkdy");

        let jamo = encode_text(
            "ㄱㅙ",
            KeyboardLayout::Korean2Bulsik,
            ImeToggle::None,
            InitialIme::Korean,
        )
        .unwrap();
        let typed_jamo: String = strokes_to_us_chars(&jamo).into_iter().collect();
        assert_eq!(typed_jamo, "rho");
    }

    #[test]
    fn rejects_unsupported_characters_and_handles_ime_toggle() {
        assert!(
            encode_text(
                "abc한글",
                KeyboardLayout::Ascii,
                ImeToggle::None,
                InitialIme::English
            )
            .is_err()
        );

        assert!(
            encode_text(
                "한글 abc",
                KeyboardLayout::Korean2Bulsik,
                ImeToggle::None,
                InitialIme::Korean
            )
            .is_err()
        );

        assert!(
            encode_text(
                "한글🚀",
                KeyboardLayout::Korean2Bulsik,
                ImeToggle::RightAlt,
                InitialIme::English
            )
            .is_err()
        );

        let mixed = encode_text(
            "가 a",
            KeyboardLayout::Korean2Bulsik,
            ImeToggle::RightAlt,
            InitialIme::English,
        )
        .unwrap();
        // RightAlt -> 가(rk) -> space -> RightAlt(to EN) -> a
        assert_eq!(
            mixed[0],
            KeyStroke {
                modifier: MOD_RALT,
                key_code: 0,
                post_delay_ms: 80
            }
        );
        assert_eq!(mixed[1].key_code, key_char('r').unwrap());
        assert_eq!(mixed[2].key_code, key_char('k').unwrap());
        assert_eq!(mixed[3].modifier, MOD_NONE); // space (IME-neutral)
        assert_eq!(mixed[4].modifier, MOD_RALT); // toggle to English before 'a'
        assert_eq!(mixed[5].key_code, key_char('a').unwrap());
        assert_eq!(mixed.len(), 6);

        let ko_only = encode_text(
            "가 1",
            KeyboardLayout::Korean2Bulsik,
            ImeToggle::HangulKey,
            InitialIme::English,
        )
        .unwrap();
        // Hangul -> 가(rk) -> space -> 1 -> Hangul(restore to English)
        assert_eq!(ko_only.first().unwrap().key_code, KEY_HANGUL);
        assert_eq!(ko_only.last().unwrap().key_code, KEY_HANGUL);
        assert_eq!(MOD_SHIFT, 0x02);
    }
}
