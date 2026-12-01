//! Minimal HTTP/1.1 REST server for the ActuatorService (zero extra dependencies).

use crate::mcp::{self, McpHttpOutcome, parse_region};
use actuator_core::{
    ActionStep, ActuatorService, CommandRecord, CommandRequest, DeviceInfo, DeviceStatus, Lease,
    ObservationResult, ObserveOptions, ServiceError, parse_key_press,
};
use actuator_hid::{CoordinateType, ImeToggle, InitialIme, KeyboardLayout, PointTarget};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const MAX_BODY_BYTES: usize = 1024 * 1024;

pub fn serve_blocking(
    bind_addr: &str,
    service: Arc<ActuatorService>,
    expected_api_key: Option<String>,
) -> Result<(), String> {
    let listener =
        TcpListener::bind(bind_addr).map_err(|e| format!("Failed to bind {bind_addr}: {e}"))?;
    let local_addr = listener.local_addr().map_err(|e| e.to_string())?;
    let info = service
        .device_info()
        .map_err(|e| format!("Device info error: {}", e.message))?;
    println!(
        "ACTUATOR_HTTP listening=http://{local_addr} env={} device_id={} ocr_models={}",
        info.environment_label.as_str(),
        info.device_id,
        info.ocr_models_installed.len()
    );
    let stop_flag = Arc::new(AtomicBool::new(false));
    serve_listener(listener, service, expected_api_key, stop_flag);
    Ok(())
}

pub fn spawn_server(
    bind_addr: &str,
    service: Arc<ActuatorService>,
    expected_api_key: Option<String>,
) -> Result<(SocketAddr, Arc<AtomicBool>, JoinHandle<()>), String> {
    let listener =
        TcpListener::bind(bind_addr).map_err(|e| format!("Failed to bind {bind_addr}: {e}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("Failed to configure listener: {e}"))?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let stop_flag = Arc::new(AtomicBool::new(false));
    let flag_clone = Arc::clone(&stop_flag);
    let handle = thread::spawn(move || {
        serve_listener(listener, service, expected_api_key, flag_clone);
    });
    Ok((addr, stop_flag, handle))
}

fn serve_listener(
    listener: TcpListener,
    service: Arc<ActuatorService>,
    expected_api_key: Option<String>,
    stop_flag: Arc<AtomicBool>,
) {
    let api_key = Arc::new(expected_api_key.filter(|s| !s.is_empty()));
    loop {
        if stop_flag.load(Ordering::Relaxed) {
            break;
        }
        match listener.accept() {
            Ok((stream, _)) => {
                let svc = Arc::clone(&service);
                let key = Arc::clone(&api_key);
                thread::spawn(move || {
                    let _ = handle_connection(stream, &svc, key.as_deref());
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(15));
            }
            Err(_) => break,
        }
    }
}

struct HttpResponse {
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
}

impl HttpResponse {
    fn json(status: u16, json_body: String) -> Self {
        Self {
            status,
            content_type: "application/json; charset=utf-8",
            body: json_body.into_bytes(),
        }
    }

    fn error(err: &ServiceError) -> Self {
        let cmd = match &err.command_id {
            Some(id) => format!("\"{}\"", json_escape(id)),
            None => "null".into(),
        };
        let body = format!(
            "{{\"error_code\":\"{}\",\"message\":\"{}\",\"retryable\":{},\"command_id\":{}}}",
            json_escape(err.error_code),
            json_escape(&err.message),
            err.retryable,
            cmd
        );
        Self::json(err.status_code, body)
    }

    fn jpeg(bytes: Vec<u8>) -> Self {
        Self {
            status: 200,
            content_type: "image/jpeg",
            body: bytes,
        }
    }
}

fn handle_connection(
    stream: TcpStream,
    service: &ActuatorService,
    expected_api_key: Option<&str>,
) -> Result<(), String> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));
    let mut writer = stream.try_clone().map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(stream);

    let mut request_line = String::new();
    if reader
        .read_line(&mut request_line)
        .map_err(|e| e.to_string())?
        == 0
    {
        return Ok(());
    }
    let mut parts = request_line
        .trim_end_matches(['\r', '\n'])
        .split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("/");
    let path = raw_target.split('?').next().unwrap_or("/");

    let mut headers: HashMap<String, String> = HashMap::new();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).map_err(|e| e.to_string())?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let content_len = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    if content_len > MAX_BODY_BYTES {
        let resp = HttpResponse::error(&ServiceError::new(
            413,
            "PAYLOAD_TOO_LARGE",
            "Request body exceeds limit",
            false,
        ));
        return write_response(&mut writer, resp);
    }
    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        reader.read_exact(&mut body).map_err(|e| e.to_string())?;
    }

    if let Some(expected) = expected_api_key {
        let provided = headers.get("x-api-key").map(String::as_str).or_else(|| {
            headers.get("authorization").and_then(|v| {
                v.strip_prefix("Bearer ")
                    .or_else(|| v.strip_prefix("bearer "))
            })
        });
        if provided != Some(expected) {
            let resp = HttpResponse::error(&ServiceError::new(
                401,
                "UNAUTHORIZED",
                "Missing or invalid API key",
                false,
            ));
            return write_response(&mut writer, resp);
        }
    }

    let resp = dispatch(method, path, &body, service);
    write_response(&mut writer, resp)
}

fn dispatch(method: &str, path: &str, body: &[u8], service: &ActuatorService) -> HttpResponse {
    match (method, path) {
        ("GET", "/api/v1/device") => match service.device_info() {
            Ok(info) => HttpResponse::json(200, device_info_to_json(&info)),
            Err(e) => HttpResponse::error(&e),
        },
        ("GET", "/api/v1/status") => match service.status() {
            Ok(status) => HttpResponse::json(200, device_status_to_json(&status)),
            Err(e) => HttpResponse::error(&e),
        },
        ("POST", "/api/v1/control/lease") => handle_lease(body, service),
        ("POST", "/api/v1/control/stop") => handle_stop(body, service),
        ("POST", "/api/v1/control/resume") => handle_resume(body, service),
        ("POST", "/api/v1/observations") => handle_observe(body, service, "none"),
        ("POST", "/api/v1/observations/ocr") => handle_observe(body, service, "tesseract"),
        ("POST", "/api/v1/commands") => handle_command(body, service),
        ("POST", "/mcp") => match mcp::handle_mcp_http(body, service) {
            McpHttpOutcome::Json(status, json) => HttpResponse::json(status, json),
            McpHttpOutcome::AcceptedEmpty => HttpResponse {
                status: 202,
                content_type: "application/json; charset=utf-8",
                body: Vec::new(),
            },
        },
        ("GET", "/mcp") => HttpResponse::error(&ServiceError::new(
            405,
            "METHOD_NOT_ALLOWED",
            "Use POST /mcp for MCP Streamable HTTP JSON-RPC requests",
            false,
        )),
        ("GET", p) if p.starts_with("/api/v1/commands/") => {
            let cmd_id = &p["/api/v1/commands/".len()..];
            if cmd_id.is_empty() || cmd_id.contains('/') {
                return HttpResponse::error(&ServiceError::new(
                    404,
                    "NOT_FOUND",
                    "Command not found",
                    false,
                ));
            }
            match service.get_command(cmd_id) {
                Ok(Some(rec)) => HttpResponse::json(200, command_record_to_json(&rec)),
                Ok(None) => HttpResponse::error(&ServiceError::new(
                    404,
                    "NOT_FOUND",
                    "Command not found",
                    false,
                )),
                Err(e) => HttpResponse::error(&e),
            }
        }
        ("GET", p) if p.starts_with("/api/v1/images/") => {
            let img_id = &p["/api/v1/images/".len()..];
            if img_id.is_empty() || img_id.contains('/') {
                return HttpResponse::error(&ServiceError::new(
                    404,
                    "NOT_FOUND",
                    "Image not found",
                    false,
                ));
            }
            match service.get_image(img_id) {
                Ok(Some(bytes)) => HttpResponse::jpeg(bytes),
                Ok(None) => HttpResponse::error(&ServiceError::new(
                    404,
                    "NOT_FOUND",
                    "Image not found or expired",
                    false,
                )),
                Err(e) => HttpResponse::error(&e),
            }
        }
        _ => HttpResponse::error(&ServiceError::new(
            404,
            "NOT_FOUND",
            format!("Unsupported endpoint: {method} {path}"),
            false,
        )),
    }
}

fn parse_optional_json_object(body: &[u8]) -> Result<HashMap<String, JsonValue>, HttpResponse> {
    if body.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(HashMap::new());
    }
    let text = std::str::from_utf8(body).map_err(|_| {
        HttpResponse::error(&ServiceError::new(
            400,
            "INVALID_JSON",
            "Request body must be valid UTF-8",
            false,
        ))
    })?;
    match parse_json(text) {
        Ok(JsonValue::Object(map)) => Ok(map),
        Ok(_) => Err(HttpResponse::error(&ServiceError::new(
            400,
            "VALIDATION_ERROR",
            "Request body must be a JSON object",
            false,
        ))),
        Err(msg) => Err(HttpResponse::error(&ServiceError::new(
            400,
            "INVALID_JSON",
            msg,
            false,
        ))),
    }
}

fn handle_lease(body: &[u8], service: &ActuatorService) -> HttpResponse {
    let map = match parse_optional_json_object(body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let action = map
        .get("action")
        .and_then(JsonValue::as_str)
        .unwrap_or("acquire");
    let holder_id = map.get("holder_id").and_then(JsonValue::as_str);
    let lease_id = map.get("lease_id").and_then(JsonValue::as_str);
    let ttl_seconds = map.get("ttl_seconds").and_then(JsonValue::as_u64);
    match service.control_lease(action, holder_id, lease_id, ttl_seconds) {
        Ok(Some(lease)) => HttpResponse::json(
            200,
            format!(
                "{{\"status\":\"active\",\"lease\":{}}}",
                lease_to_json(&lease)
            ),
        ),
        Ok(None) => HttpResponse::json(200, "{\"status\":\"released\",\"lease\":null}".into()),
        Err(e) => HttpResponse::error(&e),
    }
}

fn handle_stop(body: &[u8], service: &ActuatorService) -> HttpResponse {
    let map = match parse_optional_json_object(body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let reason = map.get("reason").and_then(JsonValue::as_str);
    match service.stop(reason) {
        Ok(status) => HttpResponse::json(200, device_status_to_json(&status)),
        Err(e) => HttpResponse::error(&e),
    }
}

fn handle_resume(body: &[u8], service: &ActuatorService) -> HttpResponse {
    let map = match parse_optional_json_object(body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let reason = map.get("reason").and_then(JsonValue::as_str);
    match service.resume(reason) {
        Ok(status) => HttpResponse::json(200, device_status_to_json(&status)),
        Err(e) => HttpResponse::error(&e),
    }
}

fn handle_observe(body: &[u8], service: &ActuatorService, default_ocr_mode: &str) -> HttpResponse {
    let map = match parse_optional_json_object(body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let ocr_mode = map
        .get("ocr_mode")
        .and_then(JsonValue::as_str)
        .unwrap_or(default_ocr_mode)
        .to_string();
    let roi = if let Some(roi_obj) = map.get("roi").and_then(JsonValue::as_object) {
        match parse_region(roi_obj) {
            Ok(r) => Some(r),
            Err(e) => return HttpResponse::error(&e),
        }
    } else {
        None
    };
    let max_width = map
        .get("max_width")
        .and_then(JsonValue::as_u64)
        .filter(|&w| w > 0)
        .map(|w| u32::try_from(w).unwrap_or(u32::MAX));
    let include_image_base64 = map
        .get("include_image_base64")
        .and_then(JsonValue::as_bool)
        .unwrap_or(false);
    match service.observe_with_options(ObserveOptions {
        ocr_mode,
        roi,
        max_width,
        include_image_base64,
    }) {
        Ok(obs) => HttpResponse::json(200, observation_to_json(&obs)),
        Err(e) => HttpResponse::error(&e),
    }
}

fn handle_command(body: &[u8], service: &ActuatorService) -> HttpResponse {
    let map = match parse_optional_json_object(body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let Some(command_id) = map.get("command_id").and_then(JsonValue::as_str) else {
        return HttpResponse::error(&ServiceError::new(
            400,
            "VALIDATION_ERROR",
            "command_id is required",
            false,
        ));
    };
    let lease_id = map
        .get("lease_id")
        .and_then(JsonValue::as_str)
        .unwrap_or("")
        .to_string();
    let expected_screen_generation = map
        .get("expected_screen_generation")
        .and_then(JsonValue::as_u64);
    let capture_before = map
        .get("capture_before")
        .and_then(JsonValue::as_bool)
        .unwrap_or(true);
    let capture_after = map
        .get("capture_after")
        .and_then(JsonValue::as_bool)
        .unwrap_or(true);
    let Some(raw_actions) = map.get("actions").and_then(JsonValue::as_array) else {
        return HttpResponse::error(
            &ServiceError::new(400, "VALIDATION_ERROR", "actions array is required", false)
                .with_command_id(command_id),
        );
    };
    let mut actions = Vec::with_capacity(raw_actions.len());
    for (idx, item) in raw_actions.iter().enumerate() {
        match parse_action_step(item) {
            Ok(step) => actions.push(step),
            Err(msg) => {
                return HttpResponse::error(
                    &ServiceError::new(
                        400,
                        "VALIDATION_ERROR",
                        format!("Action {idx}: {msg}"),
                        false,
                    )
                    .with_command_id(command_id),
                );
            }
        }
    }
    let req = CommandRequest {
        command_id: command_id.to_string(),
        lease_id,
        expected_screen_generation,
        capture_before,
        capture_after,
        actions,
    };
    match service.execute_command(req) {
        Ok(rec) => HttpResponse::json(200, command_record_to_json(&rec)),
        Err(e) => HttpResponse::error(&e),
    }
}

fn field_val<'a>(
    obj: &'a HashMap<String, JsonValue>,
    params: &'a HashMap<String, JsonValue>,
    key: &str,
) -> Option<&'a JsonValue> {
    params.get(key).or_else(|| obj.get(key))
}

fn parse_point_target(
    obj: &HashMap<String, JsonValue>,
    params: &HashMap<String, JsonValue>,
) -> Result<PointTarget, String> {
    let coord_type = match field_val(obj, params, "coordinate_type") {
        Some(v) => CoordinateType::parse(v.as_str().ok_or("Invalid string 'coordinate_type'")?)?,
        None => CoordinateType::Pixel,
    };
    match coord_type {
        CoordinateType::Pixel => {
            let get_u16 = |k: &str| -> Result<u16, String> {
                let v = field_val(obj, params, k)
                    .and_then(JsonValue::as_u64)
                    .ok_or_else(|| format!("Missing or invalid integer '{k}'"))?;
                u16::try_from(v).map_err(|_| format!("'{k}' out of u16 range"))
            };
            Ok(PointTarget::Pixel {
                x: get_u16("x")?,
                y: get_u16("y")?,
            })
        }
        CoordinateType::Normalized => {
            let get_f64 = |k: &str| -> Result<f64, String> {
                field_val(obj, params, k)
                    .and_then(JsonValue::as_f64)
                    .ok_or_else(|| format!("Missing or invalid number '{k}'"))
            };
            Ok(PointTarget::Normalized {
                x: get_f64("x")?,
                y: get_f64("y")?,
            })
        }
        CoordinateType::Relative => {
            let get_i32_either = |primary: &str, fallback: &str| -> Result<i32, String> {
                field_val(obj, params, primary)
                    .or_else(|| field_val(obj, params, fallback))
                    .and_then(JsonValue::as_i32)
                    .ok_or_else(|| {
                        format!("Missing or invalid integer '{primary}' (or '{fallback}')")
                    })
            };
            Ok(PointTarget::Relative {
                dx: get_i32_either("dx", "x")?,
                dy: get_i32_either("dy", "y")?,
            })
        }
    }
}

pub(crate) fn parse_action_step(val: &JsonValue) -> Result<ActionStep, String> {
    let obj = val.as_object().ok_or("Each action must be an object")?;
    let step_type = obj
        .get("type")
        .and_then(JsonValue::as_str)
        .ok_or("Missing action 'type'")?;
    let params = obj
        .get("parameters")
        .and_then(JsonValue::as_object)
        .unwrap_or(obj);
    match step_type {
        "mouse_move" => Ok(ActionStep::MouseMove {
            target: parse_point_target(obj, params)?,
        }),
        "mouse_click" => {
            let button_str = field_val(obj, params, "button")
                .and_then(JsonValue::as_str)
                .unwrap_or("left");
            let button = match button_str {
                "left" => 0x01,
                "right" => 0x02,
                "middle" => 0x04,
                other => return Err(format!("Unsupported mouse button: {other}")),
            };
            Ok(ActionStep::MouseClick {
                target: parse_point_target(obj, params)?,
                button,
            })
        }
        "keyboard_type" => {
            let text = field_val(obj, params, "text")
                .and_then(JsonValue::as_str)
                .ok_or("Missing string 'text'")?;
            let layout = match field_val(obj, params, "layout") {
                Some(v) => KeyboardLayout::parse(v.as_str().ok_or("Invalid string 'layout'")?)?,
                None => KeyboardLayout::Ascii,
            };
            let ime_toggle = match field_val(obj, params, "ime_toggle") {
                Some(v) => ImeToggle::parse(v.as_str().ok_or("Invalid string 'ime_toggle'")?)?,
                None => ImeToggle::None,
            };
            let initial_ime = match field_val(obj, params, "initial_ime") {
                Some(v) => InitialIme::parse(v.as_str().ok_or("Invalid string 'initial_ime'")?)?,
                None => InitialIme::English,
            };
            Ok(ActionStep::KeyboardType {
                text: text.to_string(),
                layout,
                ime_toggle,
                initial_ime,
            })
        }
        "keyboard_press" => {
            let key = field_val(obj, params, "key")
                .and_then(JsonValue::as_str)
                .ok_or("Missing string 'key'")?;
            let modifiers = field_val(obj, params, "modifiers")
                .and_then(JsonValue::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(JsonValue::as_str)
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let (modifier, key_code) = parse_key_press(key, &modifiers)?;
            Ok(ActionStep::KeyboardPress {
                modifier,
                key_code,
                label: key.to_string(),
            })
        }
        "wait" => {
            let duration_ms = field_val(obj, params, "duration_ms")
                .and_then(JsonValue::as_u64)
                .ok_or("Missing integer 'duration_ms'")?;
            Ok(ActionStep::Wait { duration_ms })
        }
        other => Err(format!("Unsupported action type: {other}")),
    }
}

fn write_response(writer: &mut TcpStream, resp: HttpResponse) -> Result<(), String> {
    let reason = match resp.status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    };
    let header = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        resp.status,
        reason,
        resp.content_type,
        resp.body.len()
    );
    writer
        .write_all(header.as_bytes())
        .map_err(|e| e.to_string())?;
    writer.write_all(&resp.body).map_err(|e| e.to_string())?;
    writer.flush().map_err(|e| e.to_string())
}

pub(crate) fn lease_to_json(lease: &Lease) -> String {
    format!(
        "{{\"lease_id\":\"{}\",\"holder_id\":\"{}\",\"expires_at_ms\":{}}}",
        json_escape(&lease.lease_id),
        json_escape(&lease.holder_id),
        lease.expires_at_ms
    )
}

pub(crate) fn device_info_to_json(info: &DeviceInfo) -> String {
    let models = info
        .ocr_models_installed
        .iter()
        .map(|s| format!("\"{}\"", json_escape(s)))
        .collect::<Vec<_>>()
        .join(",");
    let caps = info
        .capabilities
        .iter()
        .map(|s| format!("\"{}\"", json_escape(s)))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{{\"device_id\":\"{}\",\"runtime_version\":\"{}\",\"environment_label\":\"{}\",\"ocr_models_installed\":[{}],\"screen_width\":{},\"screen_height\":{},\"capabilities\":[{}]}}",
        json_escape(&info.device_id),
        json_escape(&info.runtime_version),
        info.environment_label.as_str(),
        models,
        info.screen_width,
        info.screen_height,
        caps
    )
}

pub(crate) fn device_status_to_json(st: &DeviceStatus) -> String {
    let reason = match &st.safety_lock_reason {
        Some(r) => format!("\"{}\"", json_escape(r)),
        None => "null".into(),
    };
    let lease = match &st.active_lease {
        Some(l) => lease_to_json(l),
        None => "null".into(),
    };
    let models = st
        .ocr_models_installed
        .iter()
        .map(|s| format!("\"{}\"", json_escape(s)))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{{\"device_id\":\"{}\",\"environment_label\":\"{}\",\"capture_status\":\"{}\",\"screen_generation\":{},\"screen_width\":{},\"screen_height\":{},\"safety_locked\":{},\"safety_lock_reason\":{},\"active_lease\":{},\"frame_counter\":{},\"ocr_models_installed\":[{}]}}",
        json_escape(&st.device_id),
        st.environment_label.as_str(),
        json_escape(&st.capture_status),
        st.screen_generation,
        st.screen_width,
        st.screen_height,
        st.safety_locked,
        reason,
        lease,
        st.frame_counter,
        models
    )
}

pub(crate) fn observation_to_json(obs: &ObservationResult) -> String {
    let words = obs
        .ocr_words
        .iter()
        .map(|b| {
            format!(
                "{{\"text\":\"{}\",\"x\":{},\"y\":{},\"w\":{},\"h\":{},\"confidence\":{:.2}}}",
                json_escape(&b.text),
                b.x,
                b.y,
                b.w,
                b.h,
                b.confidence
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let detail = match &obs.ocr_detail {
        Some(d) => format!("\"{}\"", json_escape(d)),
        None => "null".into(),
    };
    let roi_json = match obs.roi {
        Some(r) => format!(
            "{{\"x\":{},\"y\":{},\"width\":{},\"height\":{}}}",
            r.x, r.y, r.width, r.height
        ),
        None => "null".into(),
    };
    let img_b64_field = match &obs.image_base64 {
        Some(b) => format!(",\"image_base64\":\"{}\"", json_escape(b)),
        None => String::new(),
    };
    format!(
        "{{\"observation_id\":\"{}\",\"frame_id\":{},\"screen_generation\":{},\"captured_at_ms\":{},\"width\":{},\"height\":{},\"output_width\":{},\"output_height\":{},\"roi\":{},\"image_id\":\"{}\",\"capture_status\":\"{}\",\"changed_ratio\":{:.6},\"stable\":{},\"ocr_status\":\"{}\",\"ocr_engine\":\"{}\",\"ocr_detail\":{},\"ocr_words\":[{}]{}}}",
        json_escape(&obs.observation_id),
        obs.frame_id,
        obs.screen_generation,
        obs.captured_at_ms,
        obs.width,
        obs.height,
        obs.output_width,
        obs.output_height,
        roi_json,
        json_escape(&obs.image_id),
        json_escape(&obs.capture_status),
        obs.changed_ratio,
        obs.stable,
        json_escape(&obs.ocr_status),
        json_escape(&obs.ocr_engine),
        detail,
        words,
        img_b64_field
    )
}

pub(crate) fn command_record_to_json(rec: &CommandRecord) -> String {
    let opt_str = |s: &Option<String>| match s {
        Some(v) => format!("\"{}\"", json_escape(v)),
        None => "null".into(),
    };
    let changed = match rec.changed_ratio {
        Some(v) => format!("{v:.6}"),
        None => "null".into(),
    };
    let steps = rec
        .steps
        .iter()
        .map(|s| {
            format!(
                "{{\"step_index\":{},\"step_type\":\"{}\",\"status\":\"{}\",\"detail\":{}}}",
                s.step_index,
                json_escape(&s.step_type),
                json_escape(&s.status),
                opt_str(&s.detail)
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{{\"command_id\":\"{}\",\"execution_status\":\"{}\",\"verification_status\":\"{}\",\"screen_generation\":{},\"before_observation_id\":{},\"after_observation_id\":{},\"changed_ratio\":{},\"error_code\":{},\"message\":{},\"steps\":[{}]}}",
        json_escape(&rec.command_id),
        json_escape(&rec.execution_status),
        json_escape(&rec.verification_status),
        rec.screen_generation,
        opt_str(&rec.before_observation_id),
        opt_str(&rec.after_observation_id),
        changed,
        opt_str(&rec.error_code),
        opt_str(&rec.message),
        steps
    )
}

pub fn json_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<JsonValue>),
    Object(HashMap<String, JsonValue>),
}

impl JsonValue {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Number(n) if *n >= 0.0 && n.fract() == 0.0 && *n <= u64::MAX as f64 => {
                Some(*n as u64)
            }
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Number(n) if n.is_finite() => Some(*n),
            _ => None,
        }
    }

    pub fn as_i32(&self) -> Option<i32> {
        match self {
            Self::Number(n)
                if n.fract() == 0.0 && *n >= f64::from(i32::MIN) && *n <= f64::from(i32::MAX) =>
            {
                Some(*n as i32)
            }
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&Vec<JsonValue>> {
        match self {
            Self::Array(a) => Some(a),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&HashMap<String, JsonValue>> {
        match self {
            Self::Object(o) => Some(o),
            _ => None,
        }
    }
}

pub fn parse_json(input: &str) -> Result<JsonValue, String> {
    let mut parser = JsonParser {
        bytes: input.as_bytes(),
        pos: 0,
    };
    let val = parser.parse_value()?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return Err("Trailing characters after JSON value".into());
    }
    Ok(val)
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self) -> Result<JsonValue, String> {
        match self.peek() {
            Some(b'n') => self.expect_literal(b"null", JsonValue::Null),
            Some(b't') => self.expect_literal(b"true", JsonValue::Bool(true)),
            Some(b'f') => self.expect_literal(b"false", JsonValue::Bool(false)),
            Some(b'"') => self.parse_string().map(JsonValue::String),
            Some(b'[') => self.parse_array(),
            Some(b'{') => self.parse_object(),
            Some(b'-') | Some(b'0'..=b'9') => self.parse_number(),
            _ => Err("Unexpected token in JSON".into()),
        }
    }

    fn expect_literal(&mut self, lit: &[u8], val: JsonValue) -> Result<JsonValue, String> {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(val)
        } else {
            Err("Invalid JSON literal".into())
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        if self.bytes.get(self.pos) != Some(&b'"') {
            return Err("Expected '\"'".into());
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            match b {
                b'"' => return Ok(out),
                b'\\' => {
                    let esc = *self
                        .bytes
                        .get(self.pos)
                        .ok_or("Unterminated escape in JSON string")?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\x08'),
                        b'f' => out.push('\x0c'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            if self.pos + 4 > self.bytes.len() {
                                return Err("Invalid \\u escape".into());
                            }
                            let hex = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4])
                                .map_err(|_| "Invalid \\u escape")?;
                            let code = u16::from_str_radix(hex, 16)
                                .map_err(|_| "Invalid \\u hex digits")?;
                            self.pos += 4;
                            if (0xD800..=0xDBFF).contains(&code) {
                                if self.pos + 6 <= self.bytes.len()
                                    && &self.bytes[self.pos..self.pos + 2] == b"\\u"
                                {
                                    let low_hex = std::str::from_utf8(
                                        &self.bytes[self.pos + 2..self.pos + 6],
                                    )
                                    .map_err(|_| "Invalid \\u escape")?;
                                    let low = u16::from_str_radix(low_hex, 16)
                                        .map_err(|_| "Invalid \\u hex digits")?;
                                    if (0xDC00..=0xDFFF).contains(&low) {
                                        self.pos += 6;
                                        let combined = 0x10000
                                            + ((u32::from(code) - 0xD800) << 10)
                                            + (u32::from(low) - 0xDC00);
                                        let ch = char::from_u32(combined)
                                            .ok_or("Invalid Unicode scalar")?;
                                        out.push(ch);
                                        continue;
                                    }
                                }
                                return Err("Unpaired high surrogate in JSON string".into());
                            }
                            let ch =
                                char::from_u32(u32::from(code)).ok_or("Unsupported code point")?;
                            out.push(ch);
                        }
                        _ => return Err("Invalid escape sequence".into()),
                    }
                }
                _ => {
                    let start = self.pos - 1;
                    let s = std::str::from_utf8(&self.bytes[start..])
                        .map_err(|_| "Invalid UTF-8 in JSON string")?;
                    let ch = s.chars().next().ok_or("Unexpected end of string")?;
                    out.push(ch);
                    self.pos = start + ch.len_utf8();
                }
            }
        }
        Err("Unterminated JSON string".into())
    }

    fn parse_number(&mut self) -> Result<JsonValue, String> {
        let start = self.pos;
        if self.bytes.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        while self.pos < self.bytes.len()
            && matches!(
                self.bytes[self.pos],
                b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-'
            )
        {
            self.pos += 1;
        }
        let s =
            std::str::from_utf8(&self.bytes[start..self.pos]).map_err(|_| "Invalid JSON number")?;
        let n = s
            .parse::<f64>()
            .map_err(|_| format!("Invalid JSON number: {s}"))?;
        if !n.is_finite() {
            return Err("Non-finite JSON number".into());
        }
        Ok(JsonValue::Number(n))
    }

    fn parse_array(&mut self) -> Result<JsonValue, String> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonValue::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonValue::Array(items));
                }
                _ => return Err("Expected ',' or ']' in JSON array".into()),
            }
        }
    }

    fn parse_object(&mut self) -> Result<JsonValue, String> {
        self.pos += 1; // '{'
        let mut map = HashMap::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonValue::Object(map));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            if self.peek() != Some(b':') {
                return Err("Expected ':' after object key".into());
            }
            self.pos += 1;
            let val = self.parse_value()?;
            map.insert(key, val);
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonValue::Object(map));
                }
                _ => return Err("Expected ',' or '}' in JSON object".into()),
            }
        }
    }
}
