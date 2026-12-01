// 자주 쓰는 조합키(Modifier) 상수 정의 (키보드 패킷의 첫 번째 바이트)
pub const MOD_NONE: u8 = 0x00;
pub const MOD_CTRL: u8 = 0x01; // 왼쪽 Ctrl
pub const MOD_SHIFT: u8 = 0x02; // 왼쪽 Shift
pub const MOD_ALT: u8 = 0x04; // 왼쪽 Alt
pub const MOD_WIN: u8 = 0x08; // 왼쪽 Windows(GUI) 키
pub const MOD_RCTRL: u8 = 0x10; // 오른쪽 Ctrl
pub const MOD_RSHIFT: u8 = 0x20; // 오른쪽 Shift
pub const MOD_RALT: u8 = 0x40; // 오른쪽 Alt (한국어 Windows에서 한/영 전환으로 사용되기도 함)
pub const MOD_RWIN: u8 = 0x80; // 오른쪽 Windows(GUI) 키

// 자주 쓰는 특수키 번호(Keycode) 상수 정의 (키보드 패킷의 세 번째 바이트)
pub const KEY_NONE: u8 = 0x00;
pub const KEY_ENTER: u8 = 40;
pub const KEY_ESC: u8 = 41;
pub const KEY_BACKSPACE: u8 = 42;
pub const KEY_TAB: u8 = 43;
pub const KEY_SPACE: u8 = 44;
pub const KEY_CAPSLOCK: u8 = 57;
pub const KEY_F1: u8 = 58;
pub const KEY_F2: u8 = 59;
pub const KEY_F3: u8 = 60;
pub const KEY_F4: u8 = 61;
pub const KEY_F5: u8 = 62;
pub const KEY_F6: u8 = 63;
pub const KEY_F7: u8 = 64;
pub const KEY_F8: u8 = 65;
pub const KEY_F9: u8 = 66;
pub const KEY_F10: u8 = 67;
pub const KEY_F11: u8 = 68;
pub const KEY_F12: u8 = 69;
pub const KEY_PRINTSCREEN: u8 = 70;
pub const KEY_SCROLLLOCK: u8 = 71;
pub const KEY_PAUSE: u8 = 72;
pub const KEY_INSERT: u8 = 73;
pub const KEY_HOME: u8 = 74;
pub const KEY_PAGEUP: u8 = 75;
pub const KEY_DELETE: u8 = 76;
pub const KEY_END: u8 = 77;
pub const KEY_PAGEDOWN: u8 = 78;
pub const KEY_RIGHT: u8 = 79;
pub const KEY_LEFT: u8 = 80;
pub const KEY_DOWN: u8 = 81;
pub const KEY_UP: u8 = 82;
pub const KEY_MENU: u8 = 101;
pub const KEY_HANGUL: u8 = 0x90; // USB HID Usage ID 144 (LANG1 / Hangul)
pub const KEY_HANJA: u8 = 0x91; // USB HID Usage ID 145 (LANG2 / Hanja)

/// ASCII 문자를 (USB HID Keycode, Shift 여부)로 변환 (US QWERTY 기준)
pub fn char_to_hid(ch: char) -> Option<(u8, u8)> {
    match ch {
        // 1. 알파벳
        'a'..='z' => Some((MOD_NONE, ch as u8 - b'a' + 0x04)),
        'A'..='Z' => Some((MOD_SHIFT, ch as u8 - b'A' + 0x04)),

        // 2. 숫자 (0x1E ~ 0x27)
        '1'..='9' => Some((MOD_NONE, ch as u8 - b'1' + 0x1E)),
        '0' => Some((MOD_NONE, 0x27)),

        // 3. 숫자열 Shift 특수문자 (! @ # $ % ^ & * ( ))
        '!' => Some((MOD_SHIFT, 0x1E)), // Shift + 1
        '@' => Some((MOD_SHIFT, 0x1F)), // Shift + 2
        '#' => Some((MOD_SHIFT, 0x20)), // Shift + 3
        '$' => Some((MOD_SHIFT, 0x21)), // Shift + 4
        '%' => Some((MOD_SHIFT, 0x22)), // Shift + 5
        '^' => Some((MOD_SHIFT, 0x23)), // Shift + 6
        '&' => Some((MOD_SHIFT, 0x24)), // Shift + 7
        '*' => Some((MOD_SHIFT, 0x25)), // Shift + 8
        '(' => Some((MOD_SHIFT, 0x26)), // Shift + 9
        ')' => Some((MOD_SHIFT, 0x27)), // Shift + 0

        // 4. 공백 및 제어 문자
        '\n' | '\r' => Some((MOD_NONE, 0x28)), // Enter
        '\x1b' => Some((MOD_NONE, 0x29)),      // Escape
        '\x08' => Some((MOD_NONE, 0x2A)),      // Backspace
        '\t' => Some((MOD_NONE, 0x2B)),        // Tab
        ' ' => Some((MOD_NONE, 0x2C)),         // Space

        // 5. 기호 및 문장부호 (기본 / Shift 조합 쌍)
        '-' => Some((MOD_NONE, 0x2D)),
        '_' => Some((MOD_SHIFT, 0x2D)),
        '=' => Some((MOD_NONE, 0x2E)),
        '+' => Some((MOD_SHIFT, 0x2E)),
        '[' => Some((MOD_NONE, 0x2F)),
        '{' => Some((MOD_SHIFT, 0x2F)),
        ']' => Some((MOD_NONE, 0x30)),
        '}' => Some((MOD_SHIFT, 0x30)),
        '\\' => Some((MOD_NONE, 0x31)),
        '|' => Some((MOD_SHIFT, 0x31)),
        ';' => Some((MOD_NONE, 0x33)),
        ':' => Some((MOD_SHIFT, 0x33)),
        '\'' => Some((MOD_NONE, 0x34)),
        '"' => Some((MOD_SHIFT, 0x34)),
        '`' => Some((MOD_NONE, 0x35)),
        '~' => Some((MOD_SHIFT, 0x35)),
        ',' => Some((MOD_NONE, 0x36)),
        '<' => Some((MOD_SHIFT, 0x36)),
        '.' => Some((MOD_NONE, 0x37)),
        '>' => Some((MOD_SHIFT, 0x37)),
        '/' => Some((MOD_NONE, 0x38)),
        '?' => Some((MOD_SHIFT, 0x38)),

        _ => None,
    }
}

pub fn key_char(ch: char) -> Option<u8> {
    match ch {
        // 1. 알파벳
        'a'..='z' => Some(ch as u8 - b'a' + 0x04),
        'A'..='Z' => Some(ch as u8 - b'A' + 0x04),

        // 2. 숫자 (0x1E ~ 0x27)
        '1'..='9' => Some(ch as u8 - b'1' + 0x1E),
        '0' => Some(0x27),
        _ => None,
    }
}

fn modifier_bit(name: &str) -> Option<u8> {
    match name.trim().to_ascii_lowercase().as_str() {
        "ctrl" | "control" | "lctrl" | "left_ctrl" | "left-ctrl" => Some(MOD_CTRL),
        "shift" | "lshift" | "left_shift" | "left-shift" => Some(MOD_SHIFT),
        "alt" | "lalt" | "left_alt" | "left-alt" => Some(MOD_ALT),
        "win" | "meta" | "super" | "gui" | "lwin" | "left_win" | "left-win" => Some(MOD_WIN),
        "rctrl" | "right_ctrl" | "right-ctrl" => Some(MOD_RCTRL),
        "rshift" | "right_shift" | "right-shift" => Some(MOD_RSHIFT),
        "ralt" | "right_alt" | "right-alt" => Some(MOD_RALT),
        "rwin" | "right_win" | "right-win" => Some(MOD_RWIN),
        _ => None,
    }
}

pub fn parse_key_press(key: &str, modifiers: &[String]) -> Result<(u8, u8), String> {
    let mut mod_byte = MOD_NONE;
    for m in modifiers {
        let bit = modifier_bit(m).ok_or_else(|| format!("Unsupported modifier: {m}"))?;
        mod_byte |= bit;
    }
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Err("Key must not be empty".into());
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(bit) = modifier_bit(&lower) {
        return Ok((mod_byte | bit, KEY_NONE));
    }
    let code = match lower.as_str() {
        "enter" | "return" => KEY_ENTER,
        "esc" | "escape" => KEY_ESC,
        "backspace" | "bs" => KEY_BACKSPACE,
        "tab" => KEY_TAB,
        "space" => KEY_SPACE,
        "capslock" | "caps_lock" => KEY_CAPSLOCK,
        "f1" => KEY_F1,
        "f2" => KEY_F2,
        "f3" => KEY_F3,
        "f4" => KEY_F4,
        "f5" => KEY_F5,
        "f6" => KEY_F6,
        "f7" => KEY_F7,
        "f8" => KEY_F8,
        "f9" => KEY_F9,
        "f10" => KEY_F10,
        "f11" => KEY_F11,
        "f12" => KEY_F12,
        "printscreen" | "print_screen" | "prtsc" => KEY_PRINTSCREEN,
        "scrolllock" | "scroll_lock" => KEY_SCROLLLOCK,
        "pause" | "break" => KEY_PAUSE,
        "insert" | "ins" => KEY_INSERT,
        "home" => KEY_HOME,
        "pageup" | "page_up" | "pgup" => KEY_PAGEUP,
        "delete" | "del" => KEY_DELETE,
        "end" => KEY_END,
        "pagedown" | "page_down" | "pgdn" => KEY_PAGEDOWN,
        "right" => KEY_RIGHT,
        "left" => KEY_LEFT,
        "down" => KEY_DOWN,
        "up" => KEY_UP,
        "menu" | "apps" => KEY_MENU,
        "hangul" | "lang1" | "kor_eng" => KEY_HANGUL,
        "hanja" | "lang2" => KEY_HANJA,
        _ if trimmed.chars().count() == 1 => {
            let ch = trimmed.chars().next().unwrap();
            if let Some(k) = key_char(ch) {
                k
            } else if let Some((m, k)) = char_to_hid(ch) {
                mod_byte |= m;
                k
            } else {
                return Err(format!("Unsupported key for keyboard_press: {trimmed}"));
            }
        }
        _ => return Err(format!("Unsupported key for keyboard_press: {trimmed}")),
    };
    if mod_byte == 0 && code == 0 {
        return Err("Invalid empty key press".into());
    }
    Ok((mod_byte, code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn star_uses_shift_and_eight() {
        assert_eq!(char_to_hid('*'), Some((MOD_SHIFT, 0x25)));
    }

    #[test]
    fn parses_extended_keys_and_standalone_modifiers() {
        assert_eq!(parse_key_press("f1", &[]).unwrap(), (0, KEY_F1));
        assert_eq!(
            parse_key_press("delete", &["ctrl".into(), "alt".into()]).unwrap(),
            (MOD_CTRL | MOD_ALT, KEY_DELETE)
        );
        assert_eq!(parse_key_press("ralt", &[]).unwrap(), (MOD_RALT, KEY_NONE));
        assert_eq!(parse_key_press("hangul", &[]).unwrap(), (0, KEY_HANGUL));
        assert!(parse_key_press("한", &[]).is_err());
    }
}
