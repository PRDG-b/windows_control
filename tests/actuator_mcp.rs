use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use windows_control::actuator::ActuatorService;
use windows_control::actuator_http::{JsonValue, parse_json, spawn_server};

fn http_request(
    addr: std::net::SocketAddr,
    method: &str,
    path: &str,
    body: Option<&str>,
    api_key: Option<&str>,
) -> (u16, Vec<u8>) {
    let mut stream = TcpStream::connect(addr).expect("connect to test server");
    let payload = body.unwrap_or("");
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: {}\r\n",
        payload.len()
    );
    if !payload.is_empty() {
        req.push_str("Content-Type: application/json\r\n");
    }
    if let Some(key) = api_key {
        req.push_str(&format!("X-API-Key: {key}\r\n"));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).unwrap();
    if !payload.is_empty() {
        stream.write_all(payload.as_bytes()).unwrap();
    }
    stream.flush().unwrap();

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("valid HTTP response");
    let head = std::str::from_utf8(&raw[..split]).unwrap();
    let status = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse::<u16>()
        .unwrap();
    (status, raw[split + 4..].to_vec())
}

fn mcp_call(addr: std::net::SocketAddr, payload: &str, api_key: Option<&str>) -> (u16, JsonValue) {
    let (st, body) = http_request(addr, "POST", "/mcp", Some(payload), api_key);
    let val = if body.is_empty() {
        JsonValue::Null
    } else {
        parse_json(std::str::from_utf8(&body).unwrap()).unwrap()
    };
    (st, val)
}

#[test]
fn mcp_handshake_tools_list_and_auth_boundary() {
    let (svc, _) = ActuatorService::new_mock(1920, 1080);
    let (addr, stop_flag, handle) =
        spawn_server("127.0.0.1:0", Arc::new(svc), Some("mcp-secret".into())).unwrap();

    // GET /mcp with valid key -> 405 Method Not Allowed
    let (st, _) = http_request(addr, "GET", "/mcp", None, Some("mcp-secret"));
    assert_eq!(st, 405);

    // POST /mcp without API key -> 401 Unauthorized
    let (st, _) = http_request(
        addr,
        "POST",
        "/mcp",
        Some(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#),
        None,
    );
    assert_eq!(st, 401);

    // initialize
    let (st, init) = mcp_call(
        addr,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
        Some("mcp-secret"),
    );
    assert_eq!(st, 200);
    let res = init
        .as_object()
        .unwrap()
        .get("result")
        .unwrap()
        .as_object()
        .unwrap();
    assert_eq!(
        res.get("protocolVersion").unwrap().as_str(),
        Some("2025-03-26")
    );

    // notifications/initialized -> 202 Accepted
    let (st, _) = mcp_call(
        addr,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        Some("mcp-secret"),
    );
    assert_eq!(st, 202);

    // tools/list -> 15 tools, no admin resume
    let (st, list_resp) = mcp_call(
        addr,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
        Some("mcp-secret"),
    );
    assert_eq!(st, 200);
    let tools = list_resp
        .as_object()
        .unwrap()
        .get("result")
        .unwrap()
        .as_object()
        .unwrap()
        .get("tools")
        .unwrap()
        .as_array()
        .unwrap();
    let names: Vec<&str> = tools
        .iter()
        .map(|t| {
            t.as_object()
                .unwrap()
                .get("name")
                .unwrap()
                .as_str()
                .unwrap()
        })
        .collect();
    assert_eq!(names.len(), 15);
    assert!(names.contains(&"capture_screen"));
    assert!(names.contains(&"capture_region"));
    assert!(names.contains(&"recognize_text"));
    assert!(names.contains(&"mouse_click"));
    assert!(names.contains(&"stop_execution"));
    assert!(!names.iter().any(|n| n.contains("resume")));

    stop_flag.store(true, Ordering::Relaxed);
    handle.join().unwrap();
}

#[test]
fn mcp_capture_region_lease_hid_and_safety_stop() {
    let (svc, mock_state) = ActuatorService::new_mock(1920, 1080);
    let (addr, stop_flag, handle) = spawn_server("127.0.0.1:0", Arc::new(svc), None).unwrap();

    // capture_screen -> returns resized JPEG base64 image block
    let (st, cap) = mcp_call(
        addr,
        r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"capture_screen","arguments":{"max_width":640,"include_image_base64":true}}}"#,
        None,
    );
    assert_eq!(st, 200);
    let cap_res = cap
        .as_object()
        .unwrap()
        .get("result")
        .unwrap()
        .as_object()
        .unwrap();
    assert_eq!(cap_res.get("isError").unwrap().as_bool(), Some(false));
    let blocks = cap_res.get("content").unwrap().as_array().unwrap();
    assert_eq!(blocks.len(), 2);
    let meta = parse_json(
        blocks[0]
            .as_object()
            .unwrap()
            .get("text")
            .unwrap()
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let meta_obj = meta.as_object().unwrap();
    assert_eq!(meta_obj.get("width").unwrap().as_u64(), Some(1920));
    assert_eq!(meta_obj.get("output_width").unwrap().as_u64(), Some(640));
    assert_eq!(meta_obj.get("output_height").unwrap().as_u64(), Some(360));
    assert!(meta_obj.get("image_base64").is_none());
    let img_block = blocks[1].as_object().unwrap();
    assert_eq!(img_block.get("type").unwrap().as_str(), Some("image"));
    assert_eq!(
        img_block.get("mimeType").unwrap().as_str(),
        Some("image/jpeg")
    );
    let b64 = img_block.get("data").unwrap().as_str().unwrap();
    assert!(b64.starts_with("/9j/"));

    // capture_region -> crops to 320x240
    let (_, reg) = mcp_call(
        addr,
        r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"capture_region","arguments":{"x":100,"y":120,"width":320,"height":240}}}"#,
        None,
    );
    let reg_blocks = reg
        .as_object()
        .unwrap()
        .get("result")
        .unwrap()
        .as_object()
        .unwrap()
        .get("content")
        .unwrap()
        .as_array()
        .unwrap();
    let reg_meta = parse_json(
        reg_blocks[0]
            .as_object()
            .unwrap()
            .get("text")
            .unwrap()
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let reg_obj = reg_meta.as_object().unwrap();
    assert_eq!(reg_obj.get("output_width").unwrap().as_u64(), Some(320));
    assert_eq!(reg_obj.get("output_height").unwrap().as_u64(), Some(240));

    // Out-of-bounds ROI -> isError=true
    let (_, bad_reg) = mcp_call(
        addr,
        r#"{"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"capture_region","arguments":{"x":1800,"y":120,"width":320,"height":240}}}"#,
        None,
    );
    assert_eq!(
        bad_reg
            .as_object()
            .unwrap()
            .get("result")
            .unwrap()
            .as_object()
            .unwrap()
            .get("isError")
            .unwrap()
            .as_bool(),
        Some(true)
    );

    // mouse_click without lease -> isError=true
    let (_, no_lease) = mcp_call(
        addr,
        r#"{"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"mouse_click","arguments":{"x":960,"y":540,"lease_id":"none"}}}"#,
        None,
    );
    assert_eq!(
        no_lease
            .as_object()
            .unwrap()
            .get("result")
            .unwrap()
            .as_object()
            .unwrap()
            .get("isError")
            .unwrap()
            .as_bool(),
        Some(true)
    );

    // Acquire lease -> mouse_click succeeds
    let (_, lease_resp) = mcp_call(
        addr,
        r#"{"jsonrpc":"2.0","id":14,"method":"tools/call","params":{"name":"manage_lease","arguments":{"action":"acquire","holder_id":"mcp-test","ttl_seconds":60}}}"#,
        None,
    );
    let lease_text = lease_resp
        .as_object()
        .unwrap()
        .get("result")
        .unwrap()
        .as_object()
        .unwrap()
        .get("content")
        .unwrap()
        .as_array()
        .unwrap()[0]
        .as_object()
        .unwrap()
        .get("text")
        .unwrap()
        .as_str()
        .unwrap();
    let lease_json = parse_json(lease_text).unwrap();
    let lease_id = lease_json
        .as_object()
        .unwrap()
        .get("lease")
        .unwrap()
        .as_object()
        .unwrap()
        .get("lease_id")
        .unwrap()
        .as_str()
        .unwrap()
        .to_string();

    let click_req = format!(
        r#"{{"jsonrpc":"2.0","id":15,"method":"tools/call","params":{{"name":"mouse_click","arguments":{{"x":960,"y":540,"button":"left","lease_id":"{lease_id}","expected_screen_generation":1}}}}}}"#
    );
    let (_, click_resp) = mcp_call(addr, &click_req, None);
    let click_res = click_resp
        .as_object()
        .unwrap()
        .get("result")
        .unwrap()
        .as_object()
        .unwrap();
    assert_eq!(click_res.get("isError").unwrap().as_bool(), Some(false));
    let click_text = click_res.get("content").unwrap().as_array().unwrap()[0]
        .as_object()
        .unwrap()
        .get("text")
        .unwrap()
        .as_str()
        .unwrap();
    let click_obj = parse_json(click_text).unwrap();
    assert_eq!(
        click_obj
            .as_object()
            .unwrap()
            .get("execution_status")
            .unwrap()
            .as_str(),
        Some("SUCCEEDED")
    );

    // stop_execution locks HID
    let (_, stop_resp) = mcp_call(
        addr,
        r#"{"jsonrpc":"2.0","id":16,"method":"tools/call","params":{"name":"stop_execution","arguments":{"reason":"mcp_test_stop"}}}"#,
        None,
    );
    assert_eq!(
        stop_resp
            .as_object()
            .unwrap()
            .get("result")
            .unwrap()
            .as_object()
            .unwrap()
            .get("isError")
            .unwrap()
            .as_bool(),
        Some(false)
    );
    assert_eq!(mock_state.lock().unwrap().release_calls, 1);

    let click_locked = format!(
        r#"{{"jsonrpc":"2.0","id":17,"method":"tools/call","params":{{"name":"mouse_click","arguments":{{"x":100,"y":100,"lease_id":"{lease_id}","expected_screen_generation":1}}}}}}"#
    );
    let (_, locked_resp) = mcp_call(addr, &click_locked, None);
    assert_eq!(
        locked_resp
            .as_object()
            .unwrap()
            .get("result")
            .unwrap()
            .as_object()
            .unwrap()
            .get("isError")
            .unwrap()
            .as_bool(),
        Some(true)
    );

    stop_flag.store(true, Ordering::Relaxed);
    handle.join().unwrap();
}

#[test]
fn mcp_normalized_relative_and_korean_typing() {
    let (svc, mock_state) = ActuatorService::new_mock(1920, 1080);
    let (addr, stop_flag, handle) = spawn_server("127.0.0.1:0", Arc::new(svc), None).unwrap();

    let (_, lease_resp) = mcp_call(
        addr,
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"manage_lease","arguments":{"action":"acquire","holder_id":"mcp-step2","ttl_seconds":60}}}"#,
        None,
    );
    let lease_text = lease_resp
        .as_object()
        .unwrap()
        .get("result")
        .unwrap()
        .as_object()
        .unwrap()
        .get("content")
        .unwrap()
        .as_array()
        .unwrap()[0]
        .as_object()
        .unwrap()
        .get("text")
        .unwrap()
        .as_str()
        .unwrap();
    let lease_id = parse_json(lease_text)
        .unwrap()
        .as_object()
        .unwrap()
        .get("lease")
        .unwrap()
        .as_object()
        .unwrap()
        .get("lease_id")
        .unwrap()
        .as_str()
        .unwrap()
        .to_string();

    let mv1 = format!(
        r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"mouse_move","arguments":{{"coordinate_type":"normalized","x":0.5,"y":0.5,"lease_id":"{lease_id}"}}}}}}"#
    );
    let (_, r1) = mcp_call(addr, &mv1, None);
    assert_eq!(
        r1.as_object().unwrap()["result"].as_object().unwrap()["isError"].as_bool(),
        Some(false)
    );
    assert_eq!(mock_state.lock().unwrap().last_move, Some((960, 540)));

    let mv2 = format!(
        r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"mouse_move","arguments":{{"coordinate_type":"relative","dx":120,"dy":-60,"lease_id":"{lease_id}"}}}}}}"#
    );
    let (_, r2) = mcp_call(addr, &mv2, None);
    assert_eq!(
        r2.as_object().unwrap()["result"].as_object().unwrap()["isError"].as_bool(),
        Some(false)
    );
    assert_eq!(mock_state.lock().unwrap().last_move, Some((1080, 480)));

    let ko = format!(
        r#"{{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{{"name":"keyboard_type","arguments":{{"text":"안녕 1","layout":"korean_2bulsik","ime_toggle":"right_alt","initial_ime":"english","lease_id":"{lease_id}"}}}}}}"#
    );
    let (_, r3) = mcp_call(addr, &ko, None);
    assert_eq!(
        r3.as_object().unwrap()["result"].as_object().unwrap()["isError"].as_bool(),
        Some(false)
    );
    let st = mock_state.lock().unwrap();
    assert_eq!(st.typed_count, 4);
    assert_eq!(st.last_key_strokes.first(), Some(&(0x40, 0)));
    assert_eq!(st.last_key_strokes.last(), Some(&(0x40, 0)));
    drop(st);

    stop_flag.store(true, Ordering::Relaxed);
    handle.join().unwrap();
}
