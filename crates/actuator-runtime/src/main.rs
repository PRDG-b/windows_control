use actuator_core::ActuatorService;
use std::sync::Arc;

fn main() {
    if let Err(error) = run() {
        eprintln!("ERROR: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = args.first().map(String::as_str) else {
        usage();
        return Ok(());
    };
    if command == "--help" || command == "help" {
        usage();
        return Ok(());
    }
    if command == "serve-mock" {
        if args.len() != 2 {
            return Err(
                "Usage: actuator-runtime serve-mock <bind-addr> (e.g. 127.0.0.1:18080)".into(),
            );
        }
        let (service, _) = ActuatorService::new_mock(1920, 1080);
        let api_key = std::env::var("ACTUATOR_API_KEY").ok();
        return actuator_api::http::serve_blocking(&args[1], Arc::new(service), api_key);
    }
    if command == "serve" {
        if args.len() != 2 {
            return Err("Usage: actuator-runtime serve <bind-addr> (e.g. 0.0.0.0:18080)".into());
        }
        let device_id =
            std::env::var("ACTUATOR_DEVICE_ID").unwrap_or_else(|_| "rpi-actuator-01".into());
        let video_dev =
            std::env::var("ACTUATOR_VIDEO_DEV").unwrap_or_else(|_| "/dev/video0".into());
        let kbd_dev = std::env::var("ACTUATOR_KBD_DEV").unwrap_or_else(|_| "/dev/hidg0".into());
        let mouse_dev = std::env::var("ACTUATOR_MOUSE_DEV").unwrap_or_else(|_| "/dev/hidg1".into());
        let service = ActuatorService::new_real(device_id, &video_dev, &kbd_dev, &mouse_dev);
        let api_key = std::env::var("ACTUATOR_API_KEY").ok();
        return actuator_api::http::serve_blocking(&args[1], Arc::new(service), api_key);
    }
    Err("Unknown command; use --help".into())
}

fn usage() {
    println!("actuator-runtime (RPI-ACT-SDD-001 lightweight runtime, no rerun dependency)");
    println!("  actuator-runtime serve-mock <bind-addr>  Run REST + /mcp with MOCK backend.");
    println!(
        "  actuator-runtime serve <bind-addr>       Run REST + /mcp with REAL /dev/video0 and /dev/hidg* backend."
    );
}
