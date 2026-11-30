use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use windows_control::actuator::{
    parse_key_press, ActionStep, ActuatorService, CommandRequest, EnvironmentLabel,
};
use windows_control::actuator_http::{parse_json, spawn_server};

fn sample_click_cmd(command_id: &str, lease_id: &str, expected_gen: u64) -> CommandRequest {
    CommandRequest {
        command_id: command_id.into(),
        lease_id: lease_id.into(),
        expected_screen_generation: Some(expected_gen),
        capture_before: true,
        capture_after: true,
        actions: vec![ActionStep::MouseClick {
            x: 960,
            y: 540,
            button: 0x01,
        }],
    }
}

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

#[test]
fn mock_device_info_and_ocr_models_empty() {
    let (svc, _) = ActuatorService::new_mock(1920, 1080);
    let info = svc.device_info().unwrap();
    assert_eq!(info.environment_label, EnvironmentLabel::Mock);
    assert_eq!(info.environment_label.as_str(), "MOCK");
    assert!(info.ocr_models_installed.is_empty());
    assert_eq!((info.screen_width, info.screen_height), (1920, 1080));

    let obs = svc.observe(None).unwrap();
    assert_eq!(obs.ocr_status, "not_evaluated");
    assert_eq!(obs.ocr_engine, "none");
    assert_eq!(obs.screen_generation, 1);
}

#[test]
fn lease_conflict_and_release_enforced() {
    let (svc, _) = ActuatorService::new_mock(1920, 1080);
    let lease_a = svc
        .control_lease("acquire", Some("agent-a"), None, Some(60))
        .unwrap()
        .unwrap();
    let err = svc
        .control_lease("acquire", Some("agent-b"), None, Some(60))
        .unwrap_err();
    assert_eq!(err.status_code, 409);
    assert_eq!(err.error_code, "LEASE_CONFLICT");

    // Command without matching lease_id fails
    let bad_cmd = sample_click_cmd("cmd-1", "wrong-lease", 1);
    let err = svc.execute_command(bad_cmd).unwrap_err();
    assert_eq!(err.status_code, 409);
    assert_eq!(err.error_code, "LEASE_CONFLICT");

    // Release and allow agent-b
    svc.control_lease("release", None, Some(&lease_a.lease_id), None)
        .unwrap();
    let lease_b = svc
        .control_lease("acquire", Some("agent-b"), None, Some(60))
        .unwrap()
        .unwrap();
    assert_ne!(lease_a.lease_id, lease_b.lease_id);
}

#[test]
fn stop_locks_hid_and_releases_outputs_until_resume() {
    let (svc, mock_state) = ActuatorService::new_mock(1920, 1080);
    let lease = svc
        .control_lease("acquire", Some("agent-a"), None, Some(60))
        .unwrap()
        .unwrap();

    let stopped = svc.stop(Some("emergency_test")).unwrap();
    assert!(stopped.safety_locked);
    assert_eq!(mock_state.lock().unwrap().release_calls, 1);

    let err = svc
        .execute_command(sample_click_cmd("cmd-locked", &lease.lease_id, 1))
        .unwrap_err();
    assert_eq!(err.status_code, 403);
    assert_eq!(err.error_code, "SAFETY_LOCKED");
    assert_eq!(mock_state.lock().unwrap().hid_events, vec!["RELEASE_ALL"]);

    let resumed = svc.resume(Some("operator_ok")).unwrap();
    assert!(!resumed.safety_locked);

    let rec = svc
        .execute_command(sample_click_cmd("cmd-after-resume", &lease.lease_id, 1))
        .unwrap();
    assert_eq!(rec.execution_status, "SUCCEEDED");
    assert!(rec.changed_ratio.unwrap_or(0.0) > 0.0);
}

#[test]
fn capture_loss_increments_screen_generation_and_rejects_stale_commands() {
    let (svc, mock_state) = ActuatorService::new_mock(1920, 1080);
    let lease = svc
        .control_lease("acquire", Some("agent-a"), None, Some(60))
        .unwrap()
        .unwrap();
    let obs1 = svc.observe(None).unwrap();
    assert_eq!(obs1.screen_generation, 1);

    mock_state.lock().unwrap().capture_lost = true;
    let err = svc.observe(None).unwrap_err();
    assert_eq!(err.status_code, 503);
    assert_eq!(err.error_code, "CAPTURE_UNAVAILABLE");

    // General HID blocked while capture is lost
    let hid_err = svc
        .execute_command(sample_click_cmd("cmd-lost", &lease.lease_id, 1))
        .unwrap_err();
    assert_eq!(hid_err.status_code, 503);

    // Recover signal -> generation advances beyond 1
    mock_state.lock().unwrap().capture_lost = false;
    let obs2 = svc.observe(None).unwrap();
    assert!(obs2.screen_generation > obs1.screen_generation);

    // Old screen_generation is rejected
    let stale_err = svc
        .execute_command(sample_click_cmd(
            "cmd-stale",
            &lease.lease_id,
            obs1.screen_generation,
        ))
        .unwrap_err();
    assert_eq!(stale_err.status_code, 409);
    assert_eq!(stale_err.error_code, "STALE_SCREEN_GENERATION");
}

#[test]
fn prevalidation_rejects_unsupported_text_and_oob_coords_without_sending_hid() {
    let (svc, mock_state) = ActuatorService::new_mock(1920, 1080);
    let lease = svc
        .control_lease("acquire", Some("agent-a"), None, Some(60))
        .unwrap()
        .unwrap();

    let bad_text = CommandRequest {
        command_id: "cmd-bad-text".into(),
        lease_id: lease.lease_id.clone(),
        expected_screen_generation: Some(1),
        capture_before: true,
        capture_after: true,
        actions: vec![
            ActionStep::MouseClick {
                x: 100,
                y: 100,
                button: 0x01,
            },
            ActionStep::KeyboardType {
                text: "abc한글".into(),
            },
        ],
    };
    let err = svc.execute_command(bad_text).unwrap_err();
    assert_eq!(err.status_code, 400);
    assert_eq!(err.error_code, "VALIDATION_ERROR");
    assert!(mock_state.lock().unwrap().hid_events.is_empty());

    let bad_coord = CommandRequest {
        command_id: "cmd-oob".into(),
        lease_id: lease.lease_id,
        expected_screen_generation: Some(1),
        capture_before: true,
        capture_after: true,
        actions: vec![ActionStep::MouseMove { x: 1920, y: 540 }],
    };
    let err = svc.execute_command(bad_coord).unwrap_err();
    assert_eq!(err.status_code, 400);
    assert!(mock_state.lock().unwrap().hid_events.is_empty());
}

#[test]
fn duplicate_command_id_is_idempotent_and_conflict_on_mismatch() {
    let (svc, mock_state) = ActuatorService::new_mock(1920, 1080);
    let lease = svc
        .control_lease("acquire", Some("agent-a"), None, Some(60))
        .unwrap()
        .unwrap();

    let cmd = sample_click_cmd("cmd-dup", &lease.lease_id, 1);
    let r1 = svc.execute_command(cmd.clone()).unwrap();
    let count_after_first = mock_state.lock().unwrap().hid_events.len();
    assert_eq!(count_after_first, 1);

    let r2 = svc.execute_command(cmd).unwrap();
    assert_eq!(r1.command_id, r2.command_id);
    assert_eq!(r1.execution_status, r2.execution_status);
    assert_eq!(
        mock_state.lock().unwrap().hid_events.len(),
        count_after_first
    );

    let mut modified = sample_click_cmd("cmd-dup", &lease.lease_id, 1);
    modified.actions = vec![ActionStep::MouseMove { x: 200, y: 200 }];
    let conflict = svc.execute_command(modified).unwrap_err();
    assert_eq!(conflict.status_code, 409);
    assert_eq!(conflict.error_code, "IDEMPOTENCY_CONFLICT");
}

#[test]
fn key_press_parser_supports_modifiers_and_named_keys() {
    let (m, c) = parse_key_press("enter", &["ctrl".into(), "shift".into()]).unwrap();
    assert_eq!(m, 0x03);
    assert_eq!(c, 40);
    assert!(parse_key_press("한", &[]).is_err());
}

#[test]
fn http_round_trip_with_api_key_and_image_download() {
    let (svc, _) = ActuatorService::new_mock(1920, 1080);
    let svc = Arc::new(svc);
    let (addr, stop_flag, handle) =
        spawn_server("127.0.0.1:0", svc, Some("test-only-token".into())).unwrap();

    // Missing API key -> 401
    let (st, _) = http_request(addr, "GET", "/api/v1/device", None, None);
    assert_eq!(st, 401);

    // Device info -> 200 MOCK
    let (st, body) = http_request(addr, "GET", "/api/v1/device", None, Some("test-only-token"));
    assert_eq!(st, 200);
    let json = parse_json(std::str::from_utf8(&body).unwrap()).unwrap();
    assert_eq!(
        json.as_object()
            .unwrap()
            .get("environment_label")
            .unwrap()
            .as_str(),
        Some("MOCK")
    );

    // Acquire lease
    let (st, body) = http_request(
        addr,
        "POST",
        "/api/v1/control/lease",
        Some(r#"{"action":"acquire","holder_id":"pytest-agent","ttl_seconds":60}"#),
        Some("test-only-token"),
    );
    assert_eq!(st, 200);
    let lease_json = parse_json(std::str::from_utf8(&body).unwrap()).unwrap();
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

    // Observe
    let (st, body) = http_request(
        addr,
        "POST",
        "/api/v1/observations",
        Some(r#"{"ocr_mode":"none"}"#),
        Some("test-only-token"),
    );
    assert_eq!(st, 200);
    let obs_json = parse_json(std::str::from_utf8(&body).unwrap()).unwrap();
    let image_id = obs_json
        .as_object()
        .unwrap()
        .get("image_id")
        .unwrap()
        .as_str()
        .unwrap()
        .to_string();

    // Fetch JPEG image
    let (st, img_bytes) = http_request(
        addr,
        "GET",
        &format!("/api/v1/images/{image_id}"),
        None,
        Some("test-only-token"),
    );
    assert_eq!(st, 200);
    assert!(img_bytes.starts_with(&[0xff, 0xd8]));

    // Execute click command
    let cmd_body = format!(
        r#"{{"command_id":"http-cmd-1","lease_id":"{lease_id}","expected_screen_generation":1,"capture_before":true,"capture_after":true,"actions":[{{"type":"mouse_click","parameters":{{"x":960,"y":540,"button":"left"}}}}]}}"#
    );
    let (st, body) = http_request(
        addr,
        "POST",
        "/api/v1/commands",
        Some(&cmd_body),
        Some("test-only-token"),
    );
    assert_eq!(st, 200);
    let cmd_json = parse_json(std::str::from_utf8(&body).unwrap()).unwrap();
    let obj = cmd_json.as_object().unwrap();
    assert_eq!(
        obj.get("execution_status").unwrap().as_str(),
        Some("SUCCEEDED")
    );
    assert!(obj.get("task_success").is_none());

    // Fetch stored command
    let (st, _) = http_request(
        addr,
        "GET",
        "/api/v1/commands/http-cmd-1",
        None,
        Some("test-only-token"),
    );
    assert_eq!(st, 200);

    stop_flag.store(true, Ordering::Relaxed);
    handle.join().unwrap();
}
