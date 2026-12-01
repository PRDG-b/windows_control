//! Sensor + Actuator core service and hardware abstractions (RPI-ACT-SDD-001).

use actuator_capture::capture::ScreenCapture;
use actuator_capture::ocr::{self, TextBox};
use actuator_hid::controller::HidController;
use actuator_hid::guard::InputGuard;
use actuator_hid::hangul::{KeyStroke, encode_text};
use image::imageops::{FilterType, crop_imm, resize};
use image::{ImageFormat, Rgb, RgbImage};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{Cursor, Write};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub use actuator_hid::keymap::parse_key_press;
pub use actuator_hid::{ImeToggle, InitialIme, KeyboardLayout, PointTarget};

const RING_BUFFER_CAPACITY: usize = 16;
const MAX_WAIT_MS: u64 = 5_000;
const MAX_ACTIONS_PER_COMMAND: usize = 20;
const DEFAULT_LEASE_TTL_SECS: u64 = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvironmentLabel {
    Mock,
    Replay,
    Real,
}

impl EnvironmentLabel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mock => "MOCK",
            Self::Replay => "REPLAY",
            Self::Real => "REAL",
        }
    }
}

#[derive(Debug, Clone)]
pub struct CapturedFrame {
    pub width: u16,
    pub height: u16,
    pub jpeg_bytes: Vec<u8>,
    pub rgb: RgbImage,
    pub captured_at_ms: u64,
}

#[derive(Debug, Clone)]
pub struct OcrResult {
    pub status: String,
    pub engine: String,
    pub words: Vec<TextBox>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Lease {
    pub lease_id: String,
    pub holder_id: String,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub device_id: String,
    pub runtime_version: String,
    pub environment_label: EnvironmentLabel,
    pub ocr_models_installed: Vec<String>,
    pub screen_width: u16,
    pub screen_height: u16,
    pub capabilities: Vec<&'static str>,
}

#[derive(Debug, Clone)]
pub struct DeviceStatus {
    pub device_id: String,
    pub environment_label: EnvironmentLabel,
    pub capture_status: String,
    pub screen_generation: u64,
    pub screen_width: u16,
    pub screen_height: u16,
    pub safety_locked: bool,
    pub safety_lock_reason: Option<String>,
    pub active_lease: Option<Lease>,
    pub frame_counter: u64,
    pub ocr_models_installed: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

#[derive(Debug, Clone)]
pub struct ObserveOptions {
    pub ocr_mode: String,
    pub roi: Option<Region>,
    pub max_width: Option<u32>,
    pub include_image_base64: bool,
}

impl Default for ObserveOptions {
    fn default() -> Self {
        Self {
            ocr_mode: "none".into(),
            roi: None,
            max_width: None,
            include_image_base64: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ObservationResult {
    pub observation_id: String,
    pub frame_id: u64,
    pub screen_generation: u64,
    pub captured_at_ms: u64,
    pub width: u16,
    pub height: u16,
    pub output_width: u16,
    pub output_height: u16,
    pub roi: Option<Region>,
    pub image_id: String,
    pub image_base64: Option<String>,
    pub capture_status: String,
    pub changed_ratio: f64,
    pub stable: bool,
    pub ocr_status: String,
    pub ocr_engine: String,
    pub ocr_words: Vec<TextBox>,
    pub ocr_detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ActionStep {
    MouseMove {
        target: PointTarget,
    },
    MouseClick {
        target: PointTarget,
        button: u8,
    },
    KeyboardType {
        text: String,
        layout: KeyboardLayout,
        ime_toggle: ImeToggle,
        initial_ime: InitialIme,
    },
    KeyboardPress {
        modifier: u8,
        key_code: u8,
        label: String,
    },
    Wait {
        duration_ms: u64,
    },
}

impl ActionStep {
    pub fn mouse_move(x: u16, y: u16) -> Self {
        Self::MouseMove {
            target: PointTarget::Pixel { x, y },
        }
    }

    pub fn mouse_click(x: u16, y: u16, button: u8) -> Self {
        Self::MouseClick {
            target: PointTarget::Pixel { x, y },
            button,
        }
    }

    pub fn keyboard_type_ascii(text: impl Into<String>) -> Self {
        Self::KeyboardType {
            text: text.into(),
            layout: KeyboardLayout::Ascii,
            ime_toggle: ImeToggle::None,
            initial_ime: InitialIme::English,
        }
    }

    fn canonical_tag(&self) -> String {
        match self {
            Self::MouseMove { target } => format!("move:{}", target.canonical_tag()),
            Self::MouseClick { target, button } => {
                format!("click:{}:{button}", target.canonical_tag())
            }
            Self::KeyboardType {
                text,
                layout,
                ime_toggle,
                initial_ime,
            } => format!(
                "type:{}:{}:{}:{}:{}",
                layout.as_str(),
                ime_toggle.as_str(),
                initial_ime.as_str(),
                text.len(),
                fnv1a64(text.as_bytes())
            ),
            Self::KeyboardPress {
                modifier,
                key_code,
                label,
            } => format!("press:{modifier}:{key_code}:{label}"),
            Self::Wait { duration_ms } => format!("wait:{duration_ms}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CommandRequest {
    pub command_id: String,
    pub lease_id: String,
    pub expected_screen_generation: Option<u64>,
    pub capture_before: bool,
    pub capture_after: bool,
    pub actions: Vec<ActionStep>,
}

impl CommandRequest {
    fn request_hash(&self) -> String {
        let mut buf = format!(
            "gen={:?};before={};after={};",
            self.expected_screen_generation, self.capture_before, self.capture_after
        );
        for action in &self.actions {
            buf.push_str(&action.canonical_tag());
            buf.push(';');
        }
        format!("{:016x}", fnv1a64(buf.as_bytes()))
    }
}

#[derive(Debug, Clone)]
pub struct StepRecord {
    pub step_index: usize,
    pub step_type: String,
    pub status: String,
    pub detail: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CommandRecord {
    pub command_id: String,
    pub request_hash: String,
    pub execution_status: String,
    pub verification_status: String,
    pub screen_generation: u64,
    pub before_observation_id: Option<String>,
    pub after_observation_id: Option<String>,
    pub changed_ratio: Option<f64>,
    pub error_code: Option<String>,
    pub message: Option<String>,
    pub steps: Vec<StepRecord>,
}

#[derive(Debug, Clone)]
pub struct ServiceError {
    pub status_code: u16,
    pub error_code: &'static str,
    pub message: String,
    pub retryable: bool,
    pub command_id: Option<String>,
}

impl ServiceError {
    pub fn new(
        status_code: u16,
        error_code: &'static str,
        message: impl Into<String>,
        retryable: bool,
    ) -> Self {
        Self {
            status_code,
            error_code,
            message: message.into(),
            retryable,
            command_id: None,
        }
    }

    pub fn with_command_id(mut self, command_id: impl Into<String>) -> Self {
        self.command_id = Some(command_id.into());
        self
    }
}

pub trait ScreenSource: Send {
    fn detect_resolution(&mut self) -> Result<(u16, u16), String>;
    fn capture_frame(&mut self) -> Result<CapturedFrame, String>;
    fn run_ocr(&mut self, jpeg_bytes: &[u8], ocr_mode: &str) -> Result<OcrResult, String>;
}

pub trait HidSink: Send {
    fn move_to(&mut self, width: u16, height: u16, x: u16, y: u16) -> Result<(), String>;
    fn click(&mut self, width: u16, height: u16, x: u16, y: u16, button: u8) -> Result<(), String>;
    fn send_key_sequence(&mut self, strokes: &[KeyStroke], char_count: usize)
    -> Result<(), String>;
    fn send_key(&mut self, modifier: u8, key_code: u8) -> Result<(), String>;
    fn release_all(&mut self) -> Result<(), String>;
}

#[derive(Debug, Clone)]
pub struct MockDeviceState {
    pub width: u16,
    pub height: u16,
    pub capture_lost: bool,
    pub revision: u64,
    pub last_click: Option<(u16, u16)>,
    pub last_move: Option<(u16, u16)>,
    pub typed_count: usize,
    pub key_presses: usize,
    pub release_calls: usize,
    pub hid_events: Vec<String>,
    pub last_key_strokes: Vec<(u8, u8)>,
    pub mock_ocr_words: Vec<TextBox>,
    cached_revision: Option<(u64, u16, u16)>,
    cached_jpeg: Vec<u8>,
    cached_rgb: Option<RgbImage>,
}

impl MockDeviceState {
    pub fn new(width: u16, height: u16) -> Self {
        Self {
            width,
            height,
            capture_lost: false,
            revision: 0,
            last_click: None,
            last_move: None,
            typed_count: 0,
            key_presses: 0,
            release_calls: 0,
            hid_events: Vec::new(),
            last_key_strokes: Vec::new(),
            mock_ocr_words: Vec::new(),
            cached_revision: None,
            cached_jpeg: Vec::new(),
            cached_rgb: None,
        }
    }

    fn render_if_needed(&mut self) -> Result<(Vec<u8>, RgbImage), String> {
        let key = (self.revision, self.width, self.height);
        if self.cached_revision == Some(key) {
            if let Some(rgb) = &self.cached_rgb {
                return Ok((self.cached_jpeg.clone(), rgb.clone()));
            }
        }
        let w = u32::from(self.width);
        let h = u32::from(self.height);
        let mut img = RgbImage::from_pixel(w, h, Rgb([28, 36, 48]));
        // Draw a visible border/header bar so frame is non-uniform.
        for x in 0..w {
            for y in 0..36.min(h) {
                img.put_pixel(x, y, Rgb([48, 66, 92]));
            }
        }
        // Reflect latest mock HID action visibly in pixel buffer so changed_ratio > 0.
        if let Some((mx, my)) = self.last_move {
            draw_box(&mut img, mx, my, 40, 40, Rgb([70, 180, 240]));
        }
        if let Some((cx, cy)) = self.last_click {
            draw_box(&mut img, cx, cy, 120, 120, Rgb([240, 96, 64]));
        }
        if self.typed_count > 0 || self.key_presses > 0 {
            let bar_w = ((self.typed_count + self.key_presses) * 24).min(w as usize) as u32;
            for x in 40..(40 + bar_w).min(w) {
                for y in 80..120.min(h) {
                    img.put_pixel(x, y, Rgb([90, 210, 130]));
                }
            }
        }
        let mut jpeg = Vec::new();
        img.write_to(&mut Cursor::new(&mut jpeg), ImageFormat::Jpeg)
            .map_err(|e| format!("Mock JPEG encode failed: {e}"))?;
        self.cached_revision = Some(key);
        self.cached_jpeg = jpeg.clone();
        self.cached_rgb = Some(img.clone());
        Ok((jpeg, img))
    }
}

fn draw_box(img: &mut RgbImage, cx: u16, cy: u16, box_w: u32, box_h: u32, color: Rgb<u8>) {
    let w = img.width();
    let h = img.height();
    let half_w = box_w / 2;
    let half_h = box_h / 2;
    let x0 = u32::from(cx).saturating_sub(half_w);
    let y0 = u32::from(cy).saturating_sub(half_h);
    let x1 = (u32::from(cx) + half_w).min(w);
    let y1 = (u32::from(cy) + half_h).min(h);
    for x in x0..x1 {
        for y in y0..y1 {
            img.put_pixel(x, y, color);
        }
    }
}

pub struct MockScreenSource {
    state: Arc<Mutex<MockDeviceState>>,
}

impl MockScreenSource {
    pub fn new(state: Arc<Mutex<MockDeviceState>>) -> Self {
        Self { state }
    }
}

impl ScreenSource for MockScreenSource {
    fn detect_resolution(&mut self) -> Result<(u16, u16), String> {
        let guard = self.state.lock().map_err(|_| "Mock state poisoned")?;
        if guard.capture_lost {
            return Err("Mock capture signal lost".into());
        }
        Ok((guard.width, guard.height))
    }

    fn capture_frame(&mut self) -> Result<CapturedFrame, String> {
        let mut guard = self.state.lock().map_err(|_| "Mock state poisoned")?;
        if guard.capture_lost {
            return Err("Mock capture signal lost".into());
        }
        let (width, height) = (guard.width, guard.height);
        let (jpeg_bytes, rgb) = guard.render_if_needed()?;
        Ok(CapturedFrame {
            width,
            height,
            jpeg_bytes,
            rgb,
            captured_at_ms: now_epoch_ms(),
        })
    }

    fn run_ocr(&mut self, _jpeg_bytes: &[u8], ocr_mode: &str) -> Result<OcrResult, String> {
        match ocr_mode {
            "none" => Ok(OcrResult {
                status: "not_evaluated".into(),
                engine: "none".into(),
                words: Vec::new(),
                detail: Some("Local OCR model not installed; ocr_mode=none".into()),
            }),
            "tesseract" => {
                let guard = self.state.lock().map_err(|_| "Mock state poisoned")?;
                Ok(OcrResult {
                    status: "evaluated".into(),
                    engine: "mock-tesseract".into(),
                    words: guard.mock_ocr_words.clone(),
                    detail: None,
                })
            }
            _ => Err("Unsupported ocr_mode; expected 'none' or 'tesseract'".into()),
        }
    }
}

pub struct MockHidSink {
    state: Arc<Mutex<MockDeviceState>>,
}

impl MockHidSink {
    pub fn new(state: Arc<Mutex<MockDeviceState>>) -> Self {
        Self { state }
    }
}

impl HidSink for MockHidSink {
    fn move_to(&mut self, width: u16, height: u16, x: u16, y: u16) -> Result<(), String> {
        if width == 0 || height == 0 || x >= width || y >= height {
            return Err("Mouse coordinates outside screen".into());
        }
        let mut guard = self.state.lock().map_err(|_| "Mock state poisoned")?;
        guard.last_move = Some((x, y));
        guard.revision += 1;
        guard.hid_events.push(format!("MOVE {x} {y}"));
        Ok(())
    }

    fn click(&mut self, width: u16, height: u16, x: u16, y: u16, button: u8) -> Result<(), String> {
        if width == 0 || height == 0 || x >= width || y >= height {
            return Err("Mouse coordinates outside screen".into());
        }
        let mut guard = self.state.lock().map_err(|_| "Mock state poisoned")?;
        guard.last_move = Some((x, y));
        guard.last_click = Some((x, y));
        guard.revision += 1;
        guard.hid_events.push(format!("CLICK {x} {y} {button}"));
        Ok(())
    }

    fn send_key_sequence(
        &mut self,
        strokes: &[KeyStroke],
        char_count: usize,
    ) -> Result<(), String> {
        if strokes.is_empty() {
            return Err("Key stroke sequence must not be empty".into());
        }
        let mut guard = self.state.lock().map_err(|_| "Mock state poisoned")?;
        guard.typed_count += char_count;
        guard.revision += 1;
        guard.last_key_strokes = strokes.iter().map(|s| (s.modifier, s.key_code)).collect();
        guard.hid_events.push(format!(
            "TYPE {char_count} chars ({} strokes)",
            strokes.len()
        ));
        Ok(())
    }

    fn send_key(&mut self, modifier: u8, key_code: u8) -> Result<(), String> {
        let mut guard = self.state.lock().map_err(|_| "Mock state poisoned")?;
        guard.key_presses += 1;
        guard.revision += 1;
        guard.last_key_strokes = vec![(modifier, key_code)];
        guard
            .hid_events
            .push(format!("KEY 0x{modifier:02x} 0x{key_code:02x}"));
        Ok(())
    }

    fn release_all(&mut self) -> Result<(), String> {
        let mut guard = self.state.lock().map_err(|_| "Mock state poisoned")?;
        guard.release_calls += 1;
        guard.hid_events.push("RELEASE_ALL".into());
        Ok(())
    }
}

pub struct RealScreenSource {
    device_path: String,
    cached_resolution: Option<(u16, u16)>,
}

impl RealScreenSource {
    pub fn new(device_path: impl Into<String>) -> Self {
        Self {
            device_path: device_path.into(),
            cached_resolution: None,
        }
    }
}

impl ScreenSource for RealScreenSource {
    fn detect_resolution(&mut self) -> Result<(u16, u16), String> {
        let dims = ScreenCapture::detect_resolution(&self.device_path)?;
        self.cached_resolution = Some(dims);
        Ok(dims)
    }

    fn capture_frame(&mut self) -> Result<CapturedFrame, String> {
        let (w, h) = match self.cached_resolution {
            Some(dims) => dims,
            None => self.detect_resolution()?,
        };
        let camera = ScreenCapture::new(&self.device_path, u32::from(w), u32::from(h));
        let raw = match camera.capture_raw() {
            Ok(bytes) => bytes,
            Err(err) if err.contains("resolution changed") => {
                // Re-detect updated resolution on explicit change and bubble up so caller increments generation.
                let new_dims = self.detect_resolution()?;
                let retry_cam = ScreenCapture::new(
                    &self.device_path,
                    u32::from(new_dims.0),
                    u32::from(new_dims.1),
                );
                let retry_raw = retry_cam.capture_raw()?;
                let rgb = image::load_from_memory(&retry_raw)
                    .map_err(|e| format!("Failed to decode JPEG: {e}"))?
                    .to_rgb8();
                return Ok(CapturedFrame {
                    width: new_dims.0,
                    height: new_dims.1,
                    jpeg_bytes: retry_raw,
                    rgb,
                    captured_at_ms: now_epoch_ms(),
                });
            }
            Err(err) => return Err(err),
        };
        let rgb = image::load_from_memory(&raw)
            .map_err(|e| format!("Failed to decode JPEG: {e}"))?
            .to_rgb8();
        Ok(CapturedFrame {
            width: w,
            height: h,
            jpeg_bytes: raw,
            rgb,
            captured_at_ms: now_epoch_ms(),
        })
    }

    fn run_ocr(&mut self, jpeg_bytes: &[u8], ocr_mode: &str) -> Result<OcrResult, String> {
        match ocr_mode {
            "none" => Ok(OcrResult {
                status: "not_evaluated".into(),
                engine: "none".into(),
                words: Vec::new(),
                detail: Some("Local OCR model not installed; ocr_mode=none".into()),
            }),
            "tesseract" => {
                let tsv = ocr::run_ocr_from_memory(jpeg_bytes)?;
                let words = ocr::parse_tsv(&tsv)?;
                Ok(OcrResult {
                    status: "evaluated".into(),
                    engine: "tesseract".into(),
                    words,
                    detail: None,
                })
            }
            _ => Err("Unsupported ocr_mode; expected 'none' or 'tesseract'".into()),
        }
    }
}

pub struct RealHidSink {
    kbd_path: String,
    mouse_path: String,
}

impl RealHidSink {
    pub fn new(kbd_path: impl Into<String>, mouse_path: impl Into<String>) -> Self {
        Self {
            kbd_path: kbd_path.into(),
            mouse_path: mouse_path.into(),
        }
    }

    fn lock_path() -> std::path::PathBuf {
        std::env::temp_dir().join("windows-control-hid.lock")
    }
}

impl HidSink for RealHidSink {
    fn move_to(&mut self, width: u16, height: u16, x: u16, y: u16) -> Result<(), String> {
        let _guard = InputGuard::acquire(&Self::lock_path())?;
        let mut hid = HidController::new(width, height, &self.kbd_path, &self.mouse_path);
        hid.move_to(x, y)
    }

    fn click(&mut self, width: u16, height: u16, x: u16, y: u16, button: u8) -> Result<(), String> {
        let _guard = InputGuard::acquire(&Self::lock_path())?;
        let mut hid = HidController::new(width, height, &self.kbd_path, &self.mouse_path);
        hid.click_at(x, y, button)
    }

    fn send_key_sequence(
        &mut self,
        strokes: &[KeyStroke],
        char_count: usize,
    ) -> Result<(), String> {
        let _guard = InputGuard::acquire(&Self::lock_path())?;
        let mut hid = HidController::new(1920, 1080, &self.kbd_path, &self.mouse_path);
        hid.send_key_sequence(strokes, Duration::from_millis(35), char_count)
    }

    fn send_key(&mut self, modifier: u8, key_code: u8) -> Result<(), String> {
        let _guard = InputGuard::acquire(&Self::lock_path())?;
        let mut hid = HidController::new(1920, 1080, &self.kbd_path, &self.mouse_path);
        hid.send_key(modifier, key_code, 0)
    }

    fn release_all(&mut self) -> Result<(), String> {
        let mut errors = Vec::new();
        for (path, packet) in [
            (&self.kbd_path, [0u8; 8].as_slice()),
            (&self.mouse_path, [0u8; 5].as_slice()),
        ] {
            match fs::OpenOptions::new().write(true).open(path) {
                Ok(mut f) => {
                    if let Err(e) = f.write_all(packet).and_then(|_| f.flush()) {
                        errors.push(format!("{path}: {e}"));
                    }
                }
                Err(e) => errors.push(format!("{path}: {e}")),
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }
}

struct ServiceState {
    device_id: String,
    runtime_version: String,
    environment_label: EnvironmentLabel,
    ocr_models_installed: Vec<String>,
    screen_generation: u64,
    frame_counter: u64,
    screen_width: u16,
    screen_height: u16,
    cursor_pos: (u16, u16),
    capture_status: String,
    safety_locked: bool,
    safety_lock_reason: Option<String>,
    active_lease: Option<Lease>,
    commands: HashMap<String, CommandRecord>,
    images: VecDeque<(String, Vec<u8>)>,
    last_rgb: Option<RgbImage>,
    screen: Box<dyn ScreenSource>,
    hid: Box<dyn HidSink>,
}

impl ServiceState {
    fn expire_lease_if_needed(&mut self, now_ms: u64) {
        if let Some(lease) = &self.active_lease {
            if now_ms >= lease.expires_at_ms {
                self.active_lease = None;
            }
        }
    }

    fn push_image(&mut self, image_id: String, jpeg: Vec<u8>) {
        if self.images.len() >= RING_BUFFER_CAPACITY {
            self.images.pop_front();
        }
        self.images.push_back((image_id, jpeg));
    }

    fn capture_internal(&mut self, ocr_mode: &str) -> Result<ObservationResult, ServiceError> {
        let opts = ObserveOptions {
            ocr_mode: ocr_mode.to_string(),
            ..ObserveOptions::default()
        };
        self.capture_internal_with_options(&opts)
    }

    fn capture_internal_with_options(
        &mut self,
        opts: &ObserveOptions,
    ) -> Result<ObservationResult, ServiceError> {
        if let Some(roi) = opts.roi {
            if roi.width == 0 || roi.height == 0 {
                return Err(ServiceError::new(
                    400,
                    "VALIDATION_ERROR",
                    "ROI width and height must be positive",
                    false,
                ));
            }
        }
        let frame = match self.screen.capture_frame() {
            Ok(f) => f,
            Err(err) => {
                if self.capture_status == "ready" {
                    self.screen_generation += 1;
                }
                self.capture_status = "lost".into();
                return Err(ServiceError::new(
                    503,
                    "CAPTURE_UNAVAILABLE",
                    format!("Screen capture unavailable: {err}"),
                    true,
                ));
            }
        };
        if (self.screen_width > 0 && self.screen_height > 0)
            && (frame.width != self.screen_width || frame.height != self.screen_height)
        {
            self.screen_generation += 1;
            self.cursor_pos = (0, 0);
        } else if self.capture_status != "ready" {
            self.screen_generation += 1;
        }
        self.screen_width = frame.width;
        self.screen_height = frame.height;
        self.capture_status = "ready".into();

        if let Some(roi) = opts.roi {
            if u32::from(roi.x) + u32::from(roi.width) > u32::from(frame.width)
                || u32::from(roi.y) + u32::from(roi.height) > u32::from(frame.height)
            {
                return Err(ServiceError::new(
                    400,
                    "VALIDATION_ERROR",
                    format!(
                        "ROI ({},{},{}x{}) outside screen {}x{}",
                        roi.x, roi.y, roi.width, roi.height, frame.width, frame.height
                    ),
                    false,
                ));
            }
        }

        let cropped_rgb = opts.roi.map(|roi| {
            crop_imm(
                &frame.rgb,
                u32::from(roi.x),
                u32::from(roi.y),
                u32::from(roi.width),
                u32::from(roi.height),
            )
            .to_image()
        });

        let mut ocr_res = if opts.ocr_mode == "none" {
            self.screen
                .run_ocr(&[], "none")
                .map_err(|e| ServiceError::new(400, "OCR_ERROR", e, false))?
        } else if let Some(crop) = &cropped_rgb {
            let roi_jpeg = encode_rgb_jpeg(crop)
                .map_err(|e| ServiceError::new(500, "INTERNAL_ERROR", e, false))?;
            self.screen
                .run_ocr(&roi_jpeg, &opts.ocr_mode)
                .map_err(|e| ServiceError::new(400, "OCR_ERROR", e, false))?
        } else {
            self.screen
                .run_ocr(&frame.jpeg_bytes, &opts.ocr_mode)
                .map_err(|e| ServiceError::new(400, "OCR_ERROR", e, false))?
        };
        if let Some(roi) = opts.roi {
            for b in &mut ocr_res.words {
                b.x = b.x.saturating_add(roi.x);
                b.y = b.y.saturating_add(roi.y);
            }
        }

        let (output_width, output_height, image_base64) = {
            let base_ref: &RgbImage = cropped_rgb.as_ref().unwrap_or(&frame.rgb);
            let need_resize = opts
                .max_width
                .is_some_and(|mw| mw > 0 && base_ref.width() > mw);
            if need_resize {
                let max_w = opts.max_width.unwrap();
                let new_h = ((u64::from(base_ref.height()) * u64::from(max_w))
                    / u64::from(base_ref.width()))
                .max(1) as u32;
                let resized = resize(base_ref, max_w, new_h, FilterType::Triangle);
                let out_w = u16::try_from(resized.width()).unwrap_or(u16::MAX);
                let out_h = u16::try_from(resized.height()).unwrap_or(u16::MAX);
                let b64 = if opts.include_image_base64 {
                    let bytes = encode_rgb_jpeg(&resized)
                        .map_err(|e| ServiceError::new(500, "INTERNAL_ERROR", e, false))?;
                    Some(base64_encode(&bytes))
                } else {
                    None
                };
                (out_w, out_h, b64)
            } else if let Some(crop) = &cropped_rgb {
                let out_w = u16::try_from(crop.width()).unwrap_or(u16::MAX);
                let out_h = u16::try_from(crop.height()).unwrap_or(u16::MAX);
                let b64 = if opts.include_image_base64 {
                    let bytes = encode_rgb_jpeg(crop)
                        .map_err(|e| ServiceError::new(500, "INTERNAL_ERROR", e, false))?;
                    Some(base64_encode(&bytes))
                } else {
                    None
                };
                (out_w, out_h, b64)
            } else {
                let b64 = if opts.include_image_base64 {
                    Some(base64_encode(&frame.jpeg_bytes))
                } else {
                    None
                };
                (frame.width, frame.height, b64)
            }
        };

        self.frame_counter += 1;
        let frame_id = self.frame_counter;
        let changed_ratio = match &self.last_rgb {
            Some(prev) => calc_changed_ratio(prev, &frame.rgb),
            None => 0.0,
        };
        self.last_rgb = Some(frame.rgb.clone());
        let image_id = format!("img-{frame_id}");
        let observation_id = format!("obs-{frame_id}");
        self.push_image(image_id.clone(), frame.jpeg_bytes);
        Ok(ObservationResult {
            observation_id,
            frame_id,
            screen_generation: self.screen_generation,
            captured_at_ms: frame.captured_at_ms,
            width: frame.width,
            height: frame.height,
            output_width,
            output_height,
            roi: opts.roi,
            image_id,
            image_base64,
            capture_status: self.capture_status.clone(),
            changed_ratio,
            stable: changed_ratio < 0.005,
            ocr_status: ocr_res.status,
            ocr_engine: ocr_res.engine,
            ocr_words: ocr_res.words,
            ocr_detail: ocr_res.detail,
        })
    }
}

pub struct ActuatorService {
    state: Mutex<ServiceState>,
}

impl ActuatorService {
    pub fn new(
        device_id: impl Into<String>,
        environment_label: EnvironmentLabel,
        mut screen: Box<dyn ScreenSource>,
        hid: Box<dyn HidSink>,
    ) -> Self {
        let (screen_width, screen_height, capture_status) = match screen.detect_resolution() {
            Ok((w, h)) if w > 0 && h > 0 => (w, h, "ready".to_string()),
            _ => (0, 0, "lost".to_string()),
        };
        Self {
            state: Mutex::new(ServiceState {
                device_id: device_id.into(),
                runtime_version: env!("CARGO_PKG_VERSION").to_string(),
                environment_label,
                ocr_models_installed: Vec::new(),
                screen_generation: 1,
                frame_counter: 0,
                screen_width,
                screen_height,
                cursor_pos: (0, 0),
                capture_status,
                safety_locked: false,
                safety_lock_reason: None,
                active_lease: None,
                commands: HashMap::new(),
                images: VecDeque::with_capacity(RING_BUFFER_CAPACITY),
                last_rgb: None,
                screen,
                hid,
            }),
        }
    }

    pub fn new_mock(width: u16, height: u16) -> (Self, Arc<Mutex<MockDeviceState>>) {
        let mock_state = Arc::new(Mutex::new(MockDeviceState::new(width, height)));
        let screen = Box::new(MockScreenSource::new(Arc::clone(&mock_state)));
        let hid = Box::new(MockHidSink::new(Arc::clone(&mock_state)));
        let service = Self::new("rpi-actuator-mock", EnvironmentLabel::Mock, screen, hid);
        (service, mock_state)
    }

    pub fn new_real(
        device_id: impl Into<String>,
        video_dev: &str,
        kbd_dev: &str,
        mouse_dev: &str,
    ) -> Self {
        let screen = Box::new(RealScreenSource::new(video_dev));
        let hid = Box::new(RealHidSink::new(kbd_dev, mouse_dev));
        Self::new(device_id, EnvironmentLabel::Real, screen, hid)
    }

    pub fn device_info(&self) -> Result<DeviceInfo, ServiceError> {
        let guard = self
            .state
            .lock()
            .map_err(|_| ServiceError::new(500, "INTERNAL_ERROR", "State lock poisoned", false))?;
        Ok(DeviceInfo {
            device_id: guard.device_id.clone(),
            runtime_version: guard.runtime_version.clone(),
            environment_label: guard.environment_label,
            ocr_models_installed: guard.ocr_models_installed.clone(),
            screen_width: guard.screen_width,
            screen_height: guard.screen_height,
            capabilities: vec![
                "observe",
                "mouse_move",
                "mouse_click",
                "coordinates_pixel_normalized_relative",
                "keyboard_type",
                "keyboard_korean_2bulsik",
                "keyboard_press",
                "wait",
                "lease",
                "safety_stop",
            ],
        })
    }

    pub fn status(&self) -> Result<DeviceStatus, ServiceError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| ServiceError::new(500, "INTERNAL_ERROR", "State lock poisoned", false))?;
        let now_ms = now_epoch_ms();
        guard.expire_lease_if_needed(now_ms);
        Ok(DeviceStatus {
            device_id: guard.device_id.clone(),
            environment_label: guard.environment_label,
            capture_status: guard.capture_status.clone(),
            screen_generation: guard.screen_generation,
            screen_width: guard.screen_width,
            screen_height: guard.screen_height,
            safety_locked: guard.safety_locked,
            safety_lock_reason: guard.safety_lock_reason.clone(),
            active_lease: guard.active_lease.clone(),
            frame_counter: guard.frame_counter,
            ocr_models_installed: guard.ocr_models_installed.clone(),
        })
    }

    pub fn control_lease(
        &self,
        action: &str,
        holder_id: Option<&str>,
        lease_id: Option<&str>,
        ttl_seconds: Option<u64>,
    ) -> Result<Option<Lease>, ServiceError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| ServiceError::new(500, "INTERNAL_ERROR", "State lock poisoned", false))?;
        let now_ms = now_epoch_ms();
        guard.expire_lease_if_needed(now_ms);
        let ttl = ttl_seconds.unwrap_or(DEFAULT_LEASE_TTL_SECS).clamp(5, 3600);
        match action {
            "acquire" => {
                let holder = holder_id
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        ServiceError::new(
                            400,
                            "VALIDATION_ERROR",
                            "holder_id is required to acquire lease",
                            false,
                        )
                    })?;
                if let Some(existing) = &guard.active_lease {
                    if existing.holder_id != holder {
                        return Err(ServiceError::new(
                            409,
                            "LEASE_CONFLICT",
                            format!("Lease held by another holder: {}", existing.holder_id),
                            false,
                        ));
                    }
                    let renewed = Lease {
                        lease_id: existing.lease_id.clone(),
                        holder_id: existing.holder_id.clone(),
                        expires_at_ms: now_ms + ttl * 1000,
                    };
                    guard.active_lease = Some(renewed.clone());
                    return Ok(Some(renewed));
                }
                let lease = Lease {
                    lease_id: Uuid::new_v4().to_string(),
                    holder_id: holder.to_string(),
                    expires_at_ms: now_ms + ttl * 1000,
                };
                guard.active_lease = Some(lease.clone());
                Ok(Some(lease))
            }
            "renew" => {
                let lid = lease_id.ok_or_else(|| {
                    ServiceError::new(400, "VALIDATION_ERROR", "lease_id is required", false)
                })?;
                let existing = guard.active_lease.as_ref().ok_or_else(|| {
                    ServiceError::new(409, "LEASE_REQUIRED", "No active lease to renew", false)
                })?;
                if existing.lease_id != lid {
                    return Err(ServiceError::new(
                        409,
                        "LEASE_CONFLICT",
                        "Lease ID mismatch",
                        false,
                    ));
                }
                if let Some(h) = holder_id {
                    if existing.holder_id != h {
                        return Err(ServiceError::new(
                            409,
                            "LEASE_CONFLICT",
                            "Lease holder mismatch",
                            false,
                        ));
                    }
                }
                let renewed = Lease {
                    lease_id: existing.lease_id.clone(),
                    holder_id: existing.holder_id.clone(),
                    expires_at_ms: now_ms + ttl * 1000,
                };
                guard.active_lease = Some(renewed.clone());
                Ok(Some(renewed))
            }
            "release" => {
                let lid = lease_id.ok_or_else(|| {
                    ServiceError::new(400, "VALIDATION_ERROR", "lease_id is required", false)
                })?;
                let existing = guard.active_lease.as_ref().ok_or_else(|| {
                    ServiceError::new(409, "LEASE_REQUIRED", "No active lease to release", false)
                })?;
                if existing.lease_id != lid {
                    return Err(ServiceError::new(
                        409,
                        "LEASE_CONFLICT",
                        "Lease ID mismatch",
                        false,
                    ));
                }
                guard.active_lease = None;
                Ok(None)
            }
            _ => Err(ServiceError::new(
                400,
                "VALIDATION_ERROR",
                "Unsupported lease action; expected acquire, renew, or release",
                false,
            )),
        }
    }

    pub fn stop(&self, reason: Option<&str>) -> Result<DeviceStatus, ServiceError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| ServiceError::new(500, "INTERNAL_ERROR", "State lock poisoned", false))?;
        guard.safety_locked = true;
        guard.safety_lock_reason = Some(
            reason
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("operator_stop")
                .to_string(),
        );
        // Best-effort release of HID outputs; safety lock remains active regardless.
        let _ = guard.hid.release_all();
        drop(guard);
        self.status()
    }

    pub fn resume(&self, _reason: Option<&str>) -> Result<DeviceStatus, ServiceError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| ServiceError::new(500, "INTERNAL_ERROR", "State lock poisoned", false))?;
        guard.safety_locked = false;
        guard.safety_lock_reason = None;
        drop(guard);
        self.status()
    }

    pub fn observe(&self, ocr_mode: Option<&str>) -> Result<ObservationResult, ServiceError> {
        self.observe_with_options(ObserveOptions {
            ocr_mode: ocr_mode.unwrap_or("none").to_string(),
            ..ObserveOptions::default()
        })
    }

    pub fn observe_with_options(
        &self,
        opts: ObserveOptions,
    ) -> Result<ObservationResult, ServiceError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| ServiceError::new(500, "INTERNAL_ERROR", "State lock poisoned", false))?;
        guard.capture_internal_with_options(&opts)
    }

    pub fn execute_command(&self, req: CommandRequest) -> Result<CommandRecord, ServiceError> {
        if req.command_id.trim().is_empty() {
            return Err(ServiceError::new(
                400,
                "VALIDATION_ERROR",
                "command_id must not be empty",
                false,
            ));
        }
        let req_hash = req.request_hash();
        let mut guard = self
            .state
            .lock()
            .map_err(|_| ServiceError::new(500, "INTERNAL_ERROR", "State lock poisoned", false))?;
        let now_ms = now_epoch_ms();
        guard.expire_lease_if_needed(now_ms);

        // Idempotency check
        if let Some(existing) = guard.commands.get(&req.command_id) {
            if existing.request_hash == req_hash {
                return Ok(existing.clone());
            }
            return Err(ServiceError::new(
                409,
                "IDEMPOTENCY_CONFLICT",
                "command_id already used with different request payload",
                false,
            )
            .with_command_id(req.command_id));
        }

        // Pre-execution safety, capture, lease, and screen_generation gate
        if guard.safety_locked {
            return Err(ServiceError::new(
                403,
                "SAFETY_LOCKED",
                format!(
                    "Device is safety-locked: {}",
                    guard.safety_lock_reason.as_deref().unwrap_or("unspecified")
                ),
                false,
            )
            .with_command_id(req.command_id));
        }
        if guard.capture_status != "ready" || guard.screen_width == 0 || guard.screen_height == 0 {
            return Err(ServiceError::new(
                503,
                "CAPTURE_UNAVAILABLE",
                "Capture signal is lost or resolution unknown; general HID is blocked",
                true,
            )
            .with_command_id(req.command_id));
        }
        match &guard.active_lease {
            None => {
                return Err(ServiceError::new(
                    409,
                    "LEASE_REQUIRED",
                    "An active control lease is required for HID commands",
                    false,
                )
                .with_command_id(req.command_id));
            }
            Some(lease) if lease.lease_id != req.lease_id => {
                return Err(ServiceError::new(
                    409,
                    "LEASE_CONFLICT",
                    "Provided lease_id does not match active lease",
                    false,
                )
                .with_command_id(req.command_id));
            }
            Some(_) => {}
        }
        if let Some(expected_gen) = req.expected_screen_generation {
            if expected_gen != guard.screen_generation {
                return Err(ServiceError::new(
                    409,
                    "STALE_SCREEN_GENERATION",
                    format!(
                        "Expected screen_generation {expected_gen}, current is {}",
                        guard.screen_generation
                    ),
                    false,
                )
                .with_command_id(req.command_id));
            }
        }

        // Validate and resolve ALL action steps before capturing or sending ANY HID report
        let resolved_steps = validate_and_resolve_actions(
            &req.actions,
            guard.screen_width,
            guard.screen_height,
            guard.cursor_pos,
        )
        .map_err(|msg| {
            ServiceError::new(400, "VALIDATION_ERROR", msg, false)
                .with_command_id(req.command_id.clone())
        })?;

        // Optional capture_before (also refreshes capture status & generation before HID)
        let before_obs = if req.capture_before {
            let gen_before = guard.screen_generation;
            let obs = guard
                .capture_internal("none")
                .map_err(|e| e.with_command_id(req.command_id.clone()))?;
            if let Some(expected_gen) = req.expected_screen_generation {
                if obs.screen_generation != expected_gen || obs.screen_generation != gen_before {
                    return Err(ServiceError::new(
                        409,
                        "STALE_SCREEN_GENERATION",
                        "Screen generation changed during pre-action observation",
                        false,
                    )
                    .with_command_id(req.command_id));
                }
            }
            Some(obs)
        } else {
            None
        };
        let pre_rgb = guard.last_rgb.clone();
        let (width, height) = (guard.screen_width, guard.screen_height);

        // Execute steps serially
        let mut steps = Vec::with_capacity(resolved_steps.len());
        let mut failed_idx: Option<(usize, String)> = None;
        for (idx, step) in resolved_steps.iter().enumerate() {
            let step_type = step_type_name(&req.actions[idx]).to_string();
            let res = match step {
                ResolvedStep::MouseMove { x, y } => {
                    let r = guard.hid.move_to(width, height, *x, *y);
                    if r.is_ok() {
                        guard.cursor_pos = (*x, *y);
                    }
                    r
                }
                ResolvedStep::MouseClick { x, y, button } => {
                    let r = guard.hid.click(width, height, *x, *y, *button);
                    if r.is_ok() {
                        guard.cursor_pos = (*x, *y);
                    }
                    r
                }
                ResolvedStep::KeyboardType {
                    strokes,
                    char_count,
                } => guard.hid.send_key_sequence(strokes, *char_count),
                ResolvedStep::KeyboardPress { modifier, key_code } => {
                    guard.hid.send_key(*modifier, *key_code)
                }
                ResolvedStep::Wait { duration_ms } => {
                    thread::sleep(Duration::from_millis(*duration_ms));
                    Ok(())
                }
            };
            match res {
                Ok(()) => steps.push(StepRecord {
                    step_index: idx,
                    step_type,
                    status: "SUCCEEDED".into(),
                    detail: None,
                }),
                Err(err) => {
                    steps.push(StepRecord {
                        step_index: idx,
                        step_type,
                        status: "UNKNOWN".into(),
                        detail: Some(err.clone()),
                    });
                    failed_idx = Some((idx, err));
                    let _ = guard.hid.release_all();
                    break;
                }
            }
        }
        // Mark remaining skipped steps if halted early
        if let Some((idx, _)) = &failed_idx {
            for rem_idx in (*idx + 1)..req.actions.len() {
                steps.push(StepRecord {
                    step_index: rem_idx,
                    step_type: step_type_name(&req.actions[rem_idx]).to_string(),
                    status: "SKIPPED".into(),
                    detail: None,
                });
            }
        }

        // Optional capture_after
        let after_obs = if req.capture_after {
            guard.capture_internal("none").ok()
        } else {
            None
        };
        let changed_ratio = match (&pre_rgb, &guard.last_rgb) {
            (Some(a), Some(b)) if after_obs.is_some() => Some(calc_changed_ratio(a, b)),
            _ => after_obs.as_ref().map(|o| o.changed_ratio),
        };

        let (execution_status, verification_status, error_code, message) = match failed_idx {
            None => (
                "SUCCEEDED".to_string(),
                "not_evaluated".to_string(),
                None,
                None,
            ),
            Some((_, err)) => (
                "UNKNOWN".to_string(),
                "unknown".to_string(),
                Some("HID_EXECUTION_UNCERTAIN".to_string()),
                Some(err),
            ),
        };

        let record = CommandRecord {
            command_id: req.command_id.clone(),
            request_hash: req_hash,
            execution_status,
            verification_status,
            screen_generation: guard.screen_generation,
            before_observation_id: before_obs.map(|o| o.observation_id),
            after_observation_id: after_obs.map(|o| o.observation_id),
            changed_ratio,
            error_code,
            message,
            steps,
        };
        guard.commands.insert(req.command_id, record.clone());
        Ok(record)
    }

    pub fn get_command(&self, command_id: &str) -> Result<Option<CommandRecord>, ServiceError> {
        let guard = self
            .state
            .lock()
            .map_err(|_| ServiceError::new(500, "INTERNAL_ERROR", "State lock poisoned", false))?;
        Ok(guard.commands.get(command_id).cloned())
    }

    pub fn get_image(&self, image_id: &str) -> Result<Option<Vec<u8>>, ServiceError> {
        let guard = self
            .state
            .lock()
            .map_err(|_| ServiceError::new(500, "INTERNAL_ERROR", "State lock poisoned", false))?;
        Ok(guard
            .images
            .iter()
            .rev()
            .find(|(id, _)| id == image_id)
            .map(|(_, bytes)| bytes.clone()))
    }
}

enum ResolvedStep {
    MouseMove {
        x: u16,
        y: u16,
    },
    MouseClick {
        x: u16,
        y: u16,
        button: u8,
    },
    KeyboardType {
        strokes: Vec<KeyStroke>,
        char_count: usize,
    },
    KeyboardPress {
        modifier: u8,
        key_code: u8,
    },
    Wait {
        duration_ms: u64,
    },
}

fn step_type_name(step: &ActionStep) -> &'static str {
    match step {
        ActionStep::MouseMove { .. } => "mouse_move",
        ActionStep::MouseClick { .. } => "mouse_click",
        ActionStep::KeyboardType { .. } => "keyboard_type",
        ActionStep::KeyboardPress { .. } => "keyboard_press",
        ActionStep::Wait { .. } => "wait",
    }
}

fn validate_and_resolve_actions(
    actions: &[ActionStep],
    width: u16,
    height: u16,
    initial_cursor: (u16, u16),
) -> Result<Vec<ResolvedStep>, String> {
    if actions.is_empty() || actions.len() > MAX_ACTIONS_PER_COMMAND {
        return Err(format!(
            "actions must contain 1..={MAX_ACTIONS_PER_COMMAND} steps"
        ));
    }
    let mut sim_cursor = initial_cursor;
    let mut resolved = Vec::with_capacity(actions.len());
    for (idx, step) in actions.iter().enumerate() {
        match step {
            ActionStep::MouseMove { target } => {
                let (x, y) = target
                    .resolve(width, height, sim_cursor)
                    .map_err(|e| format!("Step {idx}: {e}"))?;
                sim_cursor = (x, y);
                resolved.push(ResolvedStep::MouseMove { x, y });
            }
            ActionStep::MouseClick { target, button } => {
                let (x, y) = target
                    .resolve(width, height, sim_cursor)
                    .map_err(|e| format!("Step {idx}: {e}"))?;
                sim_cursor = (x, y);
                resolved.push(ResolvedStep::MouseClick {
                    x,
                    y,
                    button: *button,
                });
            }
            ActionStep::KeyboardType {
                text,
                layout,
                ime_toggle,
                initial_ime,
            } => {
                let strokes = encode_text(text, *layout, *ime_toggle, *initial_ime)
                    .map_err(|e| format!("Step {idx}: {e}"))?;
                resolved.push(ResolvedStep::KeyboardType {
                    strokes,
                    char_count: text.chars().count(),
                });
            }
            ActionStep::KeyboardPress {
                modifier, key_code, ..
            } => {
                if *modifier == 0 && *key_code == 0 {
                    return Err(format!("Step {idx}: invalid empty key press"));
                }
                resolved.push(ResolvedStep::KeyboardPress {
                    modifier: *modifier,
                    key_code: *key_code,
                });
            }
            ActionStep::Wait { duration_ms } => {
                if *duration_ms > MAX_WAIT_MS {
                    return Err(format!(
                        "Step {idx}: wait duration_ms {duration_ms} exceeds max {MAX_WAIT_MS}"
                    ));
                }
                resolved.push(ResolvedStep::Wait {
                    duration_ms: *duration_ms,
                });
            }
        }
    }
    Ok(resolved)
}

pub fn calc_changed_ratio(img1: &RgbImage, img2: &RgbImage) -> f64 {
    let (w, h) = (
        img1.width().min(img2.width()),
        img1.height().min(img2.height()),
    );
    if w == 0 || h == 0 {
        return 1.0;
    }
    let mut changed = 0u64;
    let mut total = 0u64;
    for y in (0..h).step_by(8) {
        for x in (0..w).step_by(8) {
            let p1 = img1.get_pixel(x, y).0;
            let p2 = img2.get_pixel(x, y).0;
            let diff = (i32::from(p1[0]) - i32::from(p2[0])).abs()
                + (i32::from(p1[1]) - i32::from(p2[1])).abs()
                + (i32::from(p1[2]) - i32::from(p2[2])).abs();
            if diff > 45 {
                changed += 1;
            }
            total += 1;
        }
    }
    if total == 0 {
        0.0
    } else {
        changed as f64 / total as f64
    }
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_millis() as u64
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn encode_rgb_jpeg(img: &RgbImage) -> Result<Vec<u8>, String> {
    let mut jpeg = Vec::new();
    img.write_to(&mut Cursor::new(&mut jpeg), ImageFormat::Jpeg)
        .map_err(|e| format!("JPEG encode failed: {e}"))?;
    Ok(jpeg)
}

pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(((input.len() + 2) / 3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc4648_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
        assert_eq!(base64_encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }
}
