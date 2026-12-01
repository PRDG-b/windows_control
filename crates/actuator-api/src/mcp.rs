//! MCP Streamable HTTP (JSON-RPC 2.0, 2025-03-26) endpoint for ActuatorService.
//! Security boundary: invoked only after HTTP authentication, and never exposes admin `resume`.

use crate::http::{
    JsonValue, command_record_to_json, device_info_to_json, device_status_to_json, json_escape,
    lease_to_json, observation_to_json, parse_action_step, parse_json,
};
use actuator_core::{
    ActionStep, ActuatorService, CommandRequest, ObserveOptions, Region, ServiceError,
};
use std::collections::HashMap;
use uuid::Uuid;

const MCP_PROTOCOL_VERSION: &str = "2025-03-26";

pub enum McpHttpOutcome {
    Json(u16, String),
    AcceptedEmpty,
}

pub fn handle_mcp_http(body: &[u8], service: &ActuatorService) -> McpHttpOutcome {
    let Ok(text) = std::str::from_utf8(body) else {
        return McpHttpOutcome::Json(
            400,
            jsonrpc_error("null", -32700, "Invalid UTF-8 in request body"),
        );
    };
    let root = match parse_json(text) {
        Ok(JsonValue::Object(obj)) => obj,
        Ok(_) => {
            return McpHttpOutcome::Json(
                400,
                jsonrpc_error("null", -32600, "JSON-RPC payload must be an object"),
            );
        }
        Err(msg) => {
            return McpHttpOutcome::Json(
                400,
                jsonrpc_error("null", -32700, &format!("Parse error: {msg}")),
            );
        }
    };

    let id_opt = root.get("id").filter(|v| !matches!(v, JsonValue::Null));
    let id_json = root
        .get("id")
        .map(json_value_to_string)
        .unwrap_or_else(|| "null".into());

    let Some(method) = root.get("method").and_then(JsonValue::as_str) else {
        return McpHttpOutcome::Json(
            400,
            jsonrpc_error(&id_json, -32600, "Missing JSON-RPC 'method'"),
        );
    };

    if method == "notifications/initialized"
        || (method.starts_with("notifications/") && id_opt.is_none())
    {
        return McpHttpOutcome::AcceptedEmpty;
    }

    let params = root
        .get("params")
        .and_then(JsonValue::as_object)
        .cloned()
        .unwrap_or_default();

    let result_json = match method {
        "initialize" => Ok(handle_initialize()),
        "ping" => Ok("{}".to_string()),
        "tools/list" => Ok(handle_tools_list()),
        "tools/call" => handle_tools_call(&params, service),
        other => Err((-32601, format!("Method not found: {other}"))),
    };

    match result_json {
        Ok(res) => McpHttpOutcome::Json(
            200,
            format!("{{\"jsonrpc\":\"2.0\",\"id\":{id_json},\"result\":{res}}}"),
        ),
        Err((code, msg)) => McpHttpOutcome::Json(200, jsonrpc_error(&id_json, code, &msg)),
    }
}

fn handle_initialize() -> String {
    format!(
        "{{\"protocolVersion\":\"{}\",\"capabilities\":{{\"tools\":{{}}}},\"serverInfo\":{{\"name\":\"rpi-actuator\",\"version\":\"{}\"}}}}",
        MCP_PROTOCOL_VERSION,
        json_escape(env!("CARGO_PKG_VERSION"))
    )
}

fn handle_tools_list() -> String {
    let tools = [
        tool_schema(
            "get_device_info",
            "Get device metadata, environment_label, capabilities, screen size, and installed OCR models.",
            "{}",
            &[],
        ),
        tool_schema(
            "get_device_status",
            "Get current capture_status, screen_generation, safety_locked, active_lease, and frame_counter.",
            "{}",
            &[],
        ),
        tool_schema(
            "get_screen_info",
            "Get current screen resolution, screen_generation, and capture_status.",
            "{}",
            &[],
        ),
        tool_schema(
            "capture_screen",
            "Capture the current target screen, optionally resized and base64-encoded as JPEG, with optional OCR.",
            "{\"max_width\":{\"type\":\"integer\",\"minimum\":0,\"description\":\"Optional max width for JPEG output (default 1280; 0 disables resize)\"},\"include_image_base64\":{\"type\":\"boolean\",\"description\":\"Return image content block (default true)\"},\"ocr_mode\":{\"type\":\"string\",\"enum\":[\"none\",\"tesseract\"],\"description\":\"Optional OCR mode (default none)\"}}",
            &[],
        ),
        tool_schema(
            "capture_region",
            "Capture a rectangular ROI of the current screen in original pixel coordinates.",
            "{\"x\":{\"type\":\"integer\",\"minimum\":0},\"y\":{\"type\":\"integer\",\"minimum\":0},\"width\":{\"type\":\"integer\",\"minimum\":1},\"height\":{\"type\":\"integer\",\"minimum\":1},\"max_width\":{\"type\":\"integer\",\"minimum\":0},\"include_image_base64\":{\"type\":\"boolean\"},\"ocr_mode\":{\"type\":\"string\",\"enum\":[\"none\",\"tesseract\"]}}",
            &["x", "y", "width", "height"],
        ),
        tool_schema(
            "recognize_text",
            "Run on-demand local OCR on the full screen or an optional ROI, returning text boxes in original screen coordinates.",
            "{\"ocr_mode\":{\"type\":\"string\",\"enum\":[\"tesseract\",\"none\"],\"description\":\"OCR engine mode (default tesseract)\"},\"roi\":{\"type\":\"object\",\"properties\":{\"x\":{\"type\":\"integer\",\"minimum\":0},\"y\":{\"type\":\"integer\",\"minimum\":0},\"width\":{\"type\":\"integer\",\"minimum\":1},\"height\":{\"type\":\"integer\",\"minimum\":1}},\"required\":[\"x\",\"y\",\"width\",\"height\"]}}",
            &[],
        ),
        tool_schema(
            "mouse_move",
            "Move the USB HID mouse pointer using pixel (0..width-1), normalized (0.0..=1.0), or relative (dx/dy offset) coordinates.",
            "{\"coordinate_type\":{\"type\":\"string\",\"enum\":[\"pixel\",\"normalized\",\"relative\"],\"description\":\"Coordinate mode (default pixel)\"},\"x\":{\"type\":\"number\",\"description\":\"X pixel or normalized coordinate (or relative dx fallback)\"},\"y\":{\"type\":\"number\",\"description\":\"Y pixel or normalized coordinate (or relative dy fallback)\"},\"dx\":{\"type\":\"integer\",\"description\":\"Relative horizontal pixel delta when coordinate_type=relative\"},\"dy\":{\"type\":\"integer\",\"description\":\"Relative vertical pixel delta when coordinate_type=relative\"},\"lease_id\":{\"type\":\"string\"},\"expected_screen_generation\":{\"type\":\"integer\",\"minimum\":1},\"command_id\":{\"type\":\"string\"}}",
            &["lease_id"],
        ),
        tool_schema(
            "mouse_click",
            "Move to target coordinates (pixel/normalized/relative) and click left/right/middle mouse button.",
            "{\"coordinate_type\":{\"type\":\"string\",\"enum\":[\"pixel\",\"normalized\",\"relative\"],\"description\":\"Coordinate mode (default pixel)\"},\"x\":{\"type\":\"number\",\"description\":\"X pixel or normalized coordinate (or relative dx fallback)\"},\"y\":{\"type\":\"number\",\"description\":\"Y pixel or normalized coordinate (or relative dy fallback)\"},\"dx\":{\"type\":\"integer\",\"description\":\"Relative horizontal pixel delta when coordinate_type=relative\"},\"dy\":{\"type\":\"integer\",\"description\":\"Relative vertical pixel delta when coordinate_type=relative\"},\"button\":{\"type\":\"string\",\"enum\":[\"left\",\"right\",\"middle\"]},\"lease_id\":{\"type\":\"string\"},\"expected_screen_generation\":{\"type\":\"integer\",\"minimum\":1},\"command_id\":{\"type\":\"string\"}}",
            &["lease_id"],
        ),
        tool_schema(
            "keyboard_type",
            "Type ASCII or Korean 2-bulsik text via USB HID keyboard with optional IME toggle (validated upfront before sending any report).",
            "{\"text\":{\"type\":\"string\",\"minLength\":1},\"layout\":{\"type\":\"string\",\"enum\":[\"ascii\",\"korean_2bulsik\"],\"description\":\"Keyboard encoding layout (default ascii)\"},\"ime_toggle\":{\"type\":\"string\",\"enum\":[\"none\",\"right_alt\",\"hangul\"],\"description\":\"Optional IME switch key before/after Hangul or ASCII runs (default none)\"},\"initial_ime\":{\"type\":\"string\",\"enum\":[\"english\",\"korean\"],\"description\":\"Assumed target host IME state prior to typing (default english)\"},\"lease_id\":{\"type\":\"string\"},\"expected_screen_generation\":{\"type\":\"integer\",\"minimum\":1},\"command_id\":{\"type\":\"string\"}}",
            &["text", "lease_id"],
        ),
        tool_schema(
            "keyboard_press",
            "Press a key or standalone modifier (supports F1-F12, home/end/pageup/pagedown/insert/delete/capslock/printscreen/menu, hangul/hanja, ralt) with optional modifiers.",
            "{\"key\":{\"type\":\"string\"},\"modifiers\":{\"type\":\"array\",\"items\":{\"type\":\"string\",\"enum\":[\"ctrl\",\"shift\",\"alt\",\"win\",\"rctrl\",\"rshift\",\"ralt\",\"rwin\"]}},\"lease_id\":{\"type\":\"string\"},\"expected_screen_generation\":{\"type\":\"integer\",\"minimum\":1},\"command_id\":{\"type\":\"string\"}}",
            &["key", "lease_id"],
        ),
        tool_schema(
            "wait",
            "Pause execution up to 5000 ms (typically to wait for UI transitions before re-observation).",
            "{\"duration_ms\":{\"type\":\"integer\",\"minimum\":0,\"maximum\":5000},\"lease_id\":{\"type\":\"string\"},\"expected_screen_generation\":{\"type\":\"integer\",\"minimum\":1},\"command_id\":{\"type\":\"string\"}}",
            &["duration_ms", "lease_id"],
        ),
        tool_schema(
            "execute_actions",
            "Execute a bounded sequence (1..=20) of HID/wait steps serially with before/after capture.",
            "{\"actions\":{\"type\":\"array\",\"items\":{\"type\":\"object\"}},\"lease_id\":{\"type\":\"string\"},\"expected_screen_generation\":{\"type\":\"integer\",\"minimum\":1},\"capture_before\":{\"type\":\"boolean\"},\"capture_after\":{\"type\":\"boolean\"},\"command_id\":{\"type\":\"string\"}}",
            &["actions", "lease_id"],
        ),
        tool_schema(
            "get_execution_status",
            "Retrieve execution_status and verification_status for a previously submitted command_id.",
            "{\"command_id\":{\"type\":\"string\"}}",
            &["command_id"],
        ),
        tool_schema(
            "manage_lease",
            "Acquire, renew, or release the exclusive control lease for HID execution.",
            "{\"action\":{\"type\":\"string\",\"enum\":[\"acquire\",\"renew\",\"release\"]},\"holder_id\":{\"type\":\"string\"},\"lease_id\":{\"type\":\"string\"},\"ttl_seconds\":{\"type\":\"integer\",\"minimum\":5,\"maximum\":3600}}",
            &["action"],
        ),
        tool_schema(
            "stop_execution",
            "Engage emergency safety lock and attempt immediate release of all HID outputs.",
            "{\"reason\":{\"type\":\"string\"}}",
            &[],
        ),
    ];
    format!("{{\"tools\":[{}]}}", tools.join(","))
}

fn tool_schema(name: &str, description: &str, props_json: &str, required: &[&str]) -> String {
    let req_json = required
        .iter()
        .map(|s| format!("\"{}\"", json_escape(s)))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{{\"name\":\"{}\",\"description\":\"{}\",\"inputSchema\":{{\"type\":\"object\",\"properties\":{},\"required\":[{}]}}}}",
        json_escape(name),
        json_escape(description),
        props_json,
        req_json
    )
}

fn handle_tools_call(
    params: &HashMap<String, JsonValue>,
    service: &ActuatorService,
) -> Result<String, (i32, String)> {
    let Some(name) = params.get("name").and_then(JsonValue::as_str) else {
        return Err((-32602, "Missing tool 'name' in tools/call params".into()));
    };
    let args = params
        .get("arguments")
        .and_then(JsonValue::as_object)
        .cloned()
        .unwrap_or_default();

    let res: Result<(String, Option<String>), ServiceError> = match name {
        "get_device_info" => service
            .device_info()
            .map(|info| (device_info_to_json(&info), None)),
        "get_device_status" | "get_screen_info" => service
            .status()
            .map(|st| (device_status_to_json(&st), None)),
        "capture_screen" => call_capture_screen(&args, service),
        "capture_region" => call_capture_region(&args, service),
        "recognize_text" => call_recognize_text(&args, service),
        "mouse_move" => call_single_action("mouse_move", &args, service),
        "mouse_click" => call_single_action("mouse_click", &args, service),
        "keyboard_type" => call_single_action("keyboard_type", &args, service),
        "keyboard_press" => call_single_action("keyboard_press", &args, service),
        "wait" => call_single_action("wait", &args, service),
        "execute_actions" => call_execute_actions(&args, service),
        "get_execution_status" => call_get_execution_status(&args, service),
        "manage_lease" => call_manage_lease(&args, service),
        "stop_execution" => {
            let reason = args.get("reason").and_then(JsonValue::as_str);
            service
                .stop(reason)
                .map(|st| (device_status_to_json(&st), None))
        }
        other => return Err((-32601, format!("Unknown MCP tool: {other}"))),
    };

    match res {
        Ok((text_json, Some(img_b64))) => Ok(format!(
            "{{\"content\":[{{\"type\":\"text\",\"text\":\"{}\"}},{{\"type\":\"image\",\"data\":\"{}\",\"mimeType\":\"image/jpeg\"}}],\"isError\":false}}",
            json_escape(&text_json),
            json_escape(&img_b64)
        )),
        Ok((text_json, None)) => Ok(format!(
            "{{\"content\":[{{\"type\":\"text\",\"text\":\"{}\"}}],\"isError\":false}}",
            json_escape(&text_json)
        )),
        Err(err) => {
            let err_json = service_error_to_json(&err);
            Ok(format!(
                "{{\"content\":[{{\"type\":\"text\",\"text\":\"{}\"}}],\"isError\":true}}",
                json_escape(&err_json)
            ))
        }
    }
}

fn call_capture_screen(
    args: &HashMap<String, JsonValue>,
    service: &ActuatorService,
) -> Result<(String, Option<String>), ServiceError> {
    let ocr_mode = args
        .get("ocr_mode")
        .and_then(JsonValue::as_str)
        .unwrap_or("none")
        .to_string();
    let include_image_base64 = args
        .get("include_image_base64")
        .and_then(JsonValue::as_bool)
        .unwrap_or(true);
    let max_width = match args.get("max_width").and_then(JsonValue::as_u64) {
        Some(0) => None,
        Some(v) => Some(u32::try_from(v).unwrap_or(u32::MAX)),
        None => Some(1280),
    };
    let mut obs = service.observe_with_options(ObserveOptions {
        ocr_mode,
        roi: None,
        max_width,
        include_image_base64,
    })?;
    let img_b64 = obs.image_base64.take();
    Ok((observation_to_json(&obs), img_b64))
}

fn call_capture_region(
    args: &HashMap<String, JsonValue>,
    service: &ActuatorService,
) -> Result<(String, Option<String>), ServiceError> {
    let roi = parse_region(args)?;
    let ocr_mode = args
        .get("ocr_mode")
        .and_then(JsonValue::as_str)
        .unwrap_or("none")
        .to_string();
    let include_image_base64 = args
        .get("include_image_base64")
        .and_then(JsonValue::as_bool)
        .unwrap_or(true);
    let max_width = match args.get("max_width").and_then(JsonValue::as_u64) {
        Some(0) | None => None,
        Some(v) => Some(u32::try_from(v).unwrap_or(u32::MAX)),
    };
    let mut obs = service.observe_with_options(ObserveOptions {
        ocr_mode,
        roi: Some(roi),
        max_width,
        include_image_base64,
    })?;
    let img_b64 = obs.image_base64.take();
    Ok((observation_to_json(&obs), img_b64))
}

fn call_recognize_text(
    args: &HashMap<String, JsonValue>,
    service: &ActuatorService,
) -> Result<(String, Option<String>), ServiceError> {
    let ocr_mode = args
        .get("ocr_mode")
        .and_then(JsonValue::as_str)
        .unwrap_or("tesseract")
        .to_string();
    let roi = if let Some(roi_obj) = args.get("roi").and_then(JsonValue::as_object) {
        Some(parse_region(roi_obj)?)
    } else if args.contains_key("x") || args.contains_key("width") {
        Some(parse_region(args)?)
    } else {
        None
    };
    let obs = service.observe_with_options(ObserveOptions {
        ocr_mode,
        roi,
        max_width: None,
        include_image_base64: false,
    })?;
    Ok((observation_to_json(&obs), None))
}

fn call_single_action(
    step_type: &str,
    args: &HashMap<String, JsonValue>,
    service: &ActuatorService,
) -> Result<(String, Option<String>), ServiceError> {
    let command_id = args
        .get("command_id")
        .and_then(JsonValue::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let lease_id = args
        .get("lease_id")
        .and_then(JsonValue::as_str)
        .unwrap_or("")
        .to_string();
    let expected_screen_generation = args
        .get("expected_screen_generation")
        .and_then(JsonValue::as_u64);

    let mut action_obj = args.clone();
    action_obj.insert("type".into(), JsonValue::String(step_type.into()));
    let step = parse_action_step(&JsonValue::Object(action_obj)).map_err(|msg| {
        ServiceError::new(400, "VALIDATION_ERROR", msg, false).with_command_id(command_id.clone())
    })?;
    let capture_flag = !matches!(step, ActionStep::Wait { .. });
    let rec = service.execute_command(CommandRequest {
        command_id,
        lease_id,
        expected_screen_generation,
        capture_before: capture_flag,
        capture_after: capture_flag,
        actions: vec![step],
    })?;
    Ok((command_record_to_json(&rec), None))
}

fn call_execute_actions(
    args: &HashMap<String, JsonValue>,
    service: &ActuatorService,
) -> Result<(String, Option<String>), ServiceError> {
    let command_id = args
        .get("command_id")
        .and_then(JsonValue::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let lease_id = args
        .get("lease_id")
        .and_then(JsonValue::as_str)
        .unwrap_or("")
        .to_string();
    let expected_screen_generation = args
        .get("expected_screen_generation")
        .and_then(JsonValue::as_u64);
    let capture_before = args
        .get("capture_before")
        .and_then(JsonValue::as_bool)
        .unwrap_or(true);
    let capture_after = args
        .get("capture_after")
        .and_then(JsonValue::as_bool)
        .unwrap_or(true);
    let raw_actions = args
        .get("actions")
        .and_then(JsonValue::as_array)
        .ok_or_else(|| {
            ServiceError::new(400, "VALIDATION_ERROR", "actions array is required", false)
                .with_command_id(command_id.clone())
        })?;
    let mut actions = Vec::with_capacity(raw_actions.len());
    for (idx, item) in raw_actions.iter().enumerate() {
        let step = parse_action_step(item).map_err(|msg| {
            ServiceError::new(
                400,
                "VALIDATION_ERROR",
                format!("Action {idx}: {msg}"),
                false,
            )
            .with_command_id(command_id.clone())
        })?;
        actions.push(step);
    }
    let rec = service.execute_command(CommandRequest {
        command_id,
        lease_id,
        expected_screen_generation,
        capture_before,
        capture_after,
        actions,
    })?;
    Ok((command_record_to_json(&rec), None))
}

fn call_get_execution_status(
    args: &HashMap<String, JsonValue>,
    service: &ActuatorService,
) -> Result<(String, Option<String>), ServiceError> {
    let command_id = args
        .get("command_id")
        .and_then(JsonValue::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            ServiceError::new(400, "VALIDATION_ERROR", "command_id is required", false)
        })?;
    match service.get_command(command_id)? {
        Some(rec) => Ok((command_record_to_json(&rec), None)),
        None => Err(ServiceError::new(
            404,
            "NOT_FOUND",
            "Command not found",
            false,
        )),
    }
}

fn call_manage_lease(
    args: &HashMap<String, JsonValue>,
    service: &ActuatorService,
) -> Result<(String, Option<String>), ServiceError> {
    let action = args
        .get("action")
        .and_then(JsonValue::as_str)
        .unwrap_or("acquire");
    let holder_id = args.get("holder_id").and_then(JsonValue::as_str);
    let lease_id = args.get("lease_id").and_then(JsonValue::as_str);
    let ttl_seconds = args.get("ttl_seconds").and_then(JsonValue::as_u64);
    match service.control_lease(action, holder_id, lease_id, ttl_seconds)? {
        Some(lease) => Ok((
            format!(
                "{{\"status\":\"active\",\"lease\":{}}}",
                lease_to_json(&lease)
            ),
            None,
        )),
        None => Ok(("{\"status\":\"released\",\"lease\":null}".into(), None)),
    }
}

pub fn parse_region(obj: &HashMap<String, JsonValue>) -> Result<Region, ServiceError> {
    let get_u16 = |k: &str| -> Result<u16, ServiceError> {
        let v = obj.get(k).and_then(JsonValue::as_u64).ok_or_else(|| {
            ServiceError::new(
                400,
                "VALIDATION_ERROR",
                format!("Missing or invalid integer '{k}' in ROI"),
                false,
            )
        })?;
        u16::try_from(v).map_err(|_| {
            ServiceError::new(
                400,
                "VALIDATION_ERROR",
                format!("ROI '{k}' out of u16 range"),
                false,
            )
        })
    };
    Ok(Region {
        x: get_u16("x")?,
        y: get_u16("y")?,
        width: get_u16("width")?,
        height: get_u16("height")?,
    })
}

fn service_error_to_json(err: &ServiceError) -> String {
    let cmd = match &err.command_id {
        Some(id) => format!("\"{}\"", json_escape(id)),
        None => "null".into(),
    };
    format!(
        "{{\"error_code\":\"{}\",\"message\":\"{}\",\"retryable\":{},\"command_id\":{}}}",
        json_escape(err.error_code),
        json_escape(&err.message),
        err.retryable,
        cmd
    )
}

fn jsonrpc_error(id_json: &str, code: i32, message: &str) -> String {
    format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{id_json},\"error\":{{\"code\":{code},\"message\":\"{}\"}}}}",
        json_escape(message)
    )
}

fn json_value_to_string(v: &JsonValue) -> String {
    match v {
        JsonValue::Null => "null".into(),
        JsonValue::Bool(b) => b.to_string(),
        JsonValue::Number(n) => {
            if n.fract() == 0.0 && *n >= i64::MIN as f64 && *n <= i64::MAX as f64 {
                format!("{}", *n as i64)
            } else {
                format!("{n}")
            }
        }
        JsonValue::String(s) => format!("\"{}\"", json_escape(s)),
        JsonValue::Array(_) | JsonValue::Object(_) => "null".into(),
    }
}
