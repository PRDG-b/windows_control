use std::fs;
use std::io::Write;
use std::thread;
use std::time::Duration;

use crate::coords::pixel_to_usb_abs;
use crate::hangul::KeyStroke;
use crate::keymap;

#[derive(Debug, Clone)]
pub struct ActionLog {
    pub step: usize,
    pub description: String, // 예: CLICK (960, 540) ABS(16383,16383)
    pub pixel_pos: Option<(u16, u16)>,
}

pub struct HidController {
    // 마우스/키보드 제어기 구조체 정의
    pub screen_width: u16,  // 모니터 가로 픽셀 (예: 1920)
    pub screen_height: u16, // 모니터 세로 픽셀 (예: 1080)
    kbd_path: String,
    mouse_path: String,
    last_pos: (u16, u16), // 마지막으로 이동한 좌표 바이트
    pub history: Vec<ActionLog>,
    used: bool,
}

impl HidController {
    // 생성자
    pub fn new(screen_width: u16, screen_height: u16, kbd_path: &str, mouse_path: &str) -> Self {
        Self {
            screen_width,
            screen_height,
            kbd_path: kbd_path.to_string(),
            mouse_path: mouse_path.to_string(),
            last_pos: (0, 0),
            history: Vec::new(),
            used: false,
        }
    }

    fn record(&mut self, desc: String, pos: Option<(u16, u16)>) {
        let step = self.history.len() + 1;
        self.history.push(ActionLog {
            step,
            description: desc,
            pixel_pos: pos,
        });
        thread::sleep(Duration::from_millis(80));
    }

    // 핵심: 파일을 구조체에 계속 들고 있지 않고, 쓸 때만 잠깐 열었다가
    // 함수가 끝나는 순간 Drop 하여 KVM 점유 방지
    fn write_packet(path: &str, packet: &[u8]) -> Result<(), String> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .open(path)
            .map_err(|e| format!("디바이스 열기 실패({}): {}", path, e))?;

        match file.write_all(packet) {
            Ok(_) => {
                let _ = file.flush();
                Ok(())
            }
            Err(e) => Err(format!("Failed to Send packet: {}", e)),
        }
    }

    // (x, y) 픽셀좌표를 HID 용 4바이트 변환하는 함수
    fn to_abs_bytes(&self, x: u16, y: u16) -> Result<[u8; 4], String> {
        let (abs_x, abs_y) = pixel_to_usb_abs(x, y, self.screen_width, self.screen_height)?;
        let [xl, xh] = abs_x.to_le_bytes();
        let [yl, yh] = abs_y.to_le_bytes();
        Ok([xl, xh, yl, yh])
    }

    // ---------------------------------------------------------
    // A. 마우스 제어 (/dev/hidg1)
    // ---------------------------------------------------------
    pub fn wake_mouse(&mut self) -> Result<(), String> {
        self.move_to(960, 540)?;
        self.move_to(970, 540)
    }

    // 좌표 이동
    pub fn move_to(&mut self, x: u16, y: u16) -> Result<(), String> {
        let (abs_x, abs_y) = pixel_to_usb_abs(x, y, self.screen_width, self.screen_height)?;
        let x_bytes: [u8; 2] = abs_x.to_le_bytes();
        let y_bytes: [u8; 2] = abs_y.to_le_bytes();

        let move_packet: [u8; 5] = [0x00, x_bytes[0], x_bytes[1], y_bytes[0], y_bytes[1]];
        Self::write_packet(&self.mouse_path, &move_packet)?;
        self.used = true;
        self.last_pos = (x, y);
        self.record(
            format!("MOVE ({}, {}) ABS ({}, {})", x, y, abs_x, abs_y),
            Some((x, y)),
        );
        Ok(())
    }

    // 제자리 클릭
    pub fn click(&mut self, button: u8, click_dur: u64) -> Result<(), String> {
        let (x, y) = self.last_pos;
        let b = self.to_abs_bytes(x, y)?;

        Self::write_packet(&self.mouse_path, &[button, b[0], b[1], b[2], b[3]])?;
        self.used = true;
        thread::sleep(Duration::from_millis(click_dur));
        Self::write_packet(&self.mouse_path, &[0x00, b[0], b[1], b[2], b[3]])?;

        let abs_x = u16::from_le_bytes([b[0], b[1]]);
        let abs_y = u16::from_le_bytes([b[2], b[3]]);

        let btn_name = match button {
            0x01 => "L-CLICK",
            0x02 => "R-CLICK",
            0x04 => "M-CLICK",
            _ => "CLICK",
        };
        self.record(
            format!(
                "{} {}S ({},{}) ABS({},{})",
                btn_name, click_dur, x, y, abs_x, abs_y
            ),
            Some((x, y)),
        );

        Ok(())
    }

    // 좌표 이동 후 좌클릭
    pub fn click_at(&mut self, x: u16, y: u16, button: u8) -> Result<(), String> {
        self.move_to(x, y)?;
        self.click(button, 0)
    }

    // ---------------------------------------------------------
    // B. 키보드 제어 (/dev/hidg0)
    // ---------------------------------------------------------
    // 조합키 + 일반키 1회 눌렀다 떼기
    pub fn send_key(&mut self, modifier: u8, key_code: u8, down_dur: u64) -> Result<(), String> {
        let down = [modifier, 0x00, key_code, 0, 0, 0, 0, 0];
        let up = [0x00u8; 8];

        Self::write_packet(&self.kbd_path, &down)?;
        self.used = true;
        thread::sleep(Duration::from_secs(down_dur));
        Self::write_packet(&self.kbd_path, &up)?;

        self.record(
            format!("KEY MOD:0x{:02X} CODE:0x{:02X}", modifier, key_code),
            None,
        );
        Ok(())
    }

    // 사전 검증된 HID 키 시퀀스 송신 (민감정보 보호: 원문 텍스트를 로그에 남기지 않음)
    pub fn send_key_sequence(
        &mut self,
        strokes: &[KeyStroke],
        interval: Duration,
        char_count: usize,
    ) -> Result<(), String> {
        for stroke in strokes {
            Self::write_packet(
                &self.kbd_path,
                &[stroke.modifier, 0, stroke.key_code, 0, 0, 0, 0, 0],
            )?;
            self.used = true;
            if !interval.is_zero() {
                thread::sleep(interval);
            }
            Self::write_packet(&self.kbd_path, &[0; 8])?;
            if !interval.is_zero() {
                thread::sleep(interval);
            }
            if stroke.post_delay_ms > 0 {
                thread::sleep(Duration::from_millis(stroke.post_delay_ms));
            }
        }
        self.record(format!("TYPE {} characters", char_count), None);
        Ok(())
    }

    // 문자열 타이핑
    pub fn type_text(&mut self, text: &str) -> Result<(), String> {
        self.type_text_with_interval(text, Duration::from_millis(100))
    }

    /// Interval for each key-down/key-up; validate all text before sending any input.
    pub fn type_text_with_interval(
        &mut self,
        text: &str,
        interval: Duration,
    ) -> Result<(), String> {
        if text.chars().any(|ch| keymap::char_to_hid(ch).is_none()) {
            return Err("Unsupported text: only US keyboard characters are supported".into());
        }
        let strokes: Vec<KeyStroke> = text
            .chars()
            .filter_map(keymap::char_to_hid)
            .map(|(modifier, key_code)| KeyStroke {
                modifier,
                key_code,
                post_delay_ms: 0,
            })
            .collect();
        self.send_key_sequence(&strokes, interval, text.chars().count())
    }

    pub fn release_all(&self) -> Result<(), String> {
        let mut errors = Vec::new();
        for (path, packet) in [
            (&self.kbd_path, [0u8; 8].as_slice()),
            (&self.mouse_path, [0u8; 5].as_slice()),
        ] {
            if let Err(err) = Self::write_packet(path, packet) {
                errors.push(err);
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }
}

impl Drop for HidController {
    fn drop(&mut self) {
        if !self.used || self.screen_width == 0 || self.screen_height == 0 {
            return;
        }
        eprintln!("[Drop] Release All control of Keyboard/Mouse...");

        let _ = Self::write_packet(&self.kbd_path, &[0, 0, 0, 0, 0, 0, 0, 0]);

        let (x, y) = self.last_pos;
        if let Ok([xl, xh, yl, yh]) = self.to_abs_bytes(x, y) {
            let _ = Self::write_packet(&self.mouse_path, &[0x00, xl, xh, yl, yh]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);

    fn paths() -> (String, String) {
        let base = std::env::temp_dir().join(format!(
            "wc-hid-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&base).unwrap();
        let keyboard = base.join("keyboard");
        let mouse = base.join("mouse");
        std::fs::write(&keyboard, []).unwrap();
        std::fs::write(&mouse, []).unwrap();
        (
            keyboard.to_str().unwrap().into(),
            mouse.to_str().unwrap().into(),
        )
    }

    #[test]
    fn unsupported_text_and_invalid_coords_send_nothing_even_on_drop() {
        let (keyboard, mouse) = paths();
        {
            let mut hid = HidController::new(1920, 1080, &keyboard, &mouse);
            assert!(hid.type_text("abc한글").is_err());
            assert!(hid.move_to(1920, 0).is_err());
        }
        assert!(std::fs::read(&keyboard).unwrap().is_empty());
        assert!(std::fs::read(&mouse).unwrap().is_empty());
    }

    #[test]
    fn release_matches_device_report_sizes() {
        let (keyboard, mouse) = paths();
        {
            let mut hid = HidController::new(1920, 1080, &keyboard, &mouse);
            hid.move_to(100, 200).unwrap();
        }
        assert_eq!(std::fs::read(&keyboard).unwrap().len(), 8);
        assert_eq!(std::fs::read(&mouse).unwrap().len(), 5);
    }

    #[test]
    fn bulk_typing_logs_count_only() {
        let (keyboard, mouse) = paths();
        let mut hid = HidController::new(1920, 1080, &keyboard, &mouse);
        hid.type_text_with_interval("abc", Duration::ZERO).unwrap();
        assert_eq!(hid.history.len(), 1);
        assert_eq!(hid.history[0].description, "TYPE 3 characters");
    }

    #[test]
    fn key_sequence_writes_down_and_up_reports() {
        let (keyboard, mouse) = paths();
        let mut hid = HidController::new(1920, 1080, &keyboard, &mouse);
        let strokes = [
            KeyStroke {
                modifier: keymap::MOD_RALT,
                key_code: 0,
                post_delay_ms: 0,
            },
            KeyStroke {
                modifier: 0,
                key_code: keymap::key_char('r').unwrap(),
                post_delay_ms: 0,
            },
        ];
        hid.send_key_sequence(&strokes, Duration::ZERO, 1).unwrap();
        let written = std::fs::read(&keyboard).unwrap();
        assert_eq!(written, vec![0; 8]);
        assert_eq!(hid.history.len(), 1);
        assert_eq!(hid.history[0].description, "TYPE 1 characters");
    }
}
