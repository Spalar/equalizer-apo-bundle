//! HTTP simulator bound on 0.0.0.0:4174. Tests use an ephemeral loopback listener.

use eqapo_core::json::{self, Json};
use eqapo_core::registry::ApoMode;
use eqapo_core::sim::{eq_from_json, flags_from_json, Fault, Fixture, SimEngine};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const MAX_BODY: usize = 64 * 1024;
const BIND: &str = "0.0.0.0:4174";

fn main() {
    let listener = TcpListener::bind(BIND).unwrap_or_else(|err| {
        eprintln!("failed to bind {BIND}: {err}");
        std::process::exit(1);
    });
    eprintln!("eqapo-sim-server listening on {BIND}");
    serve(listener, Arc::new(SimEngine::new()));
}

/// Serve HTTP on `listener` until the process ends.
pub fn serve(listener: TcpListener, engine: Arc<SimEngine>) {
    for stream in listener.incoming().flatten() {
        let engine = Arc::clone(&engine);
        thread::spawn(move || {
            let _ = handle_client(stream, &engine);
        });
    }
}

fn handle_client(mut stream: TcpStream, engine: &SimEngine) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let request = match read_request(&mut stream) {
        Ok(req) => req,
        Err(err) => {
            let _ = write_response(&mut stream, 400, &error_json(&err));
            return Ok(());
        }
    };
    let (status, body) = route(engine, &request);
    write_response(&mut stream, status, &body)?;
    let _ = stream.flush();
    Ok(())
}

struct Request {
    method: String,
    path: String,
    body: Vec<u8>,
}

fn read_request(stream: &mut TcpStream) -> Result<Request, String> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 1024];
    loop {
        let n = stream.read(&mut tmp).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
        if buf.len() > MAX_BODY + 4096 {
            return Err("request too large".into());
        }
    }
    let header_end = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "incomplete request".to_string())?;
    let header_text = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = header_text.split("\r\n");
    let request_line = lines.next().ok_or_else(|| "missing request line".to_string())?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let mut content_length = 0usize;
    for line in lines {
        if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            content_length = v.trim().parse().unwrap_or(0);
        }
    }
        if content_length > MAX_BODY {
            return Err("body exceeds 64 KiB".into());
        }
        let mut body = buf[header_end + 4..].to_vec();
        while body.len() < content_length {
            let n = stream.read(&mut tmp).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&tmp[..n]);
            if body.len() > MAX_BODY {
                return Err("body exceeds 64 KiB".into());
            }
        }
        if body.len() < content_length {
            return Err("incomplete body".into());
        }
        body.truncate(content_length);
        Ok(Request { method, path, body })
}

fn route(engine: &SimEngine, req: &Request) -> (u16, String) {
    let path = req.path.split('?').next().unwrap_or(&req.path);
    match (req.method.as_str(), path) {
        ("GET", "/api/health") => (200, engine.health().stringify()),
        ("GET", "/api/eq") => (200, engine.get_eq().stringify()),
        ("PUT", "/api/eq") => put_eq(engine, &req.body),
        ("GET", "/api/devices") => (200, engine.devices().stringify()),
        ("POST", "/api/apply") => post_apply(engine, &req.body),
        ("POST", "/api/wizard") => post_wizard(engine, &req.body),
        ("GET", "/api/wizard") => (200, engine.snapshot().get("wizard").cloned().unwrap_or(Json::Null).stringify()),
        ("GET", "/api/tray") => (200, engine.get_tray().stringify()),
        ("PUT", "/api/tray") => put_tray(engine, &req.body),
        ("POST", "/api/tray/exit") => (200, engine.exit_tray().stringify()),
        ("GET", "/api/installer/status") | ("GET", "/api/installer") => {
            (200, engine.installer_status().stringify())
        }
        ("POST", "/api/installer/start") => match require_empty_body(&req.body, "start") {
            Err(resp) => resp,
            Ok(()) => match engine.installer_start() {
                Ok(v) => (200, v.stringify()),
                Err(e) => (400, error_json(&e.message())),
            },
        },
        ("POST", "/api/installer/reset") => match require_empty_body(&req.body, "reset") {
            Err(resp) => resp,
            Ok(()) => (200, engine.installer_reset().stringify()),
        },
        ("POST", "/api/installer/launch") => match require_empty_body(&req.body, "launch") {
            Err(resp) => resp,
            Ok(()) => match engine.installer_launch() {
                Ok(v) => (200, v.stringify()),
                Err(e) => (400, error_json(&e.message())),
            },
        },
        ("POST", "/api/sim/fault") => post_fault(engine, &req.body),
        ("GET", "/api/sim/state") => (200, engine.snapshot().stringify()),
        ("PUT", "/api/sim/state") => put_state(engine, &req.body),
        _ => (404, error_json("not found")),
    }
}

fn put_eq(engine: &SimEngine, body: &[u8]) -> (u16, String) {
    let before = engine.snapshot().stringify();
    match parse_object(body).and_then(|v| eq_from_json(&v).map_err(|e| e)) {
        Ok(cfg) => match engine.put_eq(cfg) {
            Ok(v) => (200, v.stringify()),
            Err(e) => (400, error_json(&e.message())),
        },
        Err(err) => {
            let _ = before;
            (400, error_json(&err))
        }
    }
}

fn post_apply(engine: &SimEngine, body: &[u8]) -> (u16, String) {
    let obj = match parse_object(body) {
        Ok(v) => v,
        Err(e) => return (400, error_json(&e)),
    };
    let device_id = match obj.get("device_id").and_then(|v| v.as_str()) {
        Some(id) if id.len() <= 256 => id.to_string(),
        Some(_) => return (400, error_json("device id is too long")),
        None => return (400, error_json("device_id is required")),
    };
    let attach = match obj.get("attach") {
        Some(v) => match v.as_bool() {
            Some(b) => b,
            None => return (400, error_json("attach must be a boolean")),
        },
        None => true,
    };
    let mode = match obj.get("mode") {
        Some(v) => {
            let Some(name) = v.as_str() else {
                return (400, error_json("unknown APO mode"));
            };
            match ApoMode::parse(name) {
                Some(mode) => mode,
                None => return (400, error_json("unknown APO mode")),
            }
        }
        None => ApoMode::LfxGfx,
    };
    let flags = match flags_from_json(obj.get("flags")) {
        Ok(f) => f,
        Err(e) => return (400, error_json(&e)),
    };
    match engine.apply(&device_id, mode, flags, attach) {
        Ok(v) => (200, v.stringify()),
        Err(eqapo_core::audio_service::AudioError::DeviceNotFound) => {
            (404, error_json("unknown device ID"))
        }
        Err(e) => (409, error_json(&e.message())),
    }
}

fn post_wizard(engine: &SimEngine, body: &[u8]) -> (u16, String) {
    let obj = match parse_object(body) {
        Ok(v) => v,
        Err(e) => return (400, error_json(&e)),
    };
    let action = match obj.get("action").and_then(|v| v.as_str()) {
        Some(a) => a,
        None => return (400, error_json("action is required")),
    };
    let device_id = obj.get("device_id").and_then(|v| v.as_str());
    if let Some(id) = device_id {
        if id.len() > 256 {
            return (400, error_json("device id is too long"));
        }
    }
    match engine.wizard_action(action, device_id) {
        Ok(v) => (200, v.stringify()),
        Err(eqapo_core::audio_service::AudioError::DeviceNotFound) => {
            (404, error_json("unknown device ID"))
        }
        Err(e) => (409, error_json(&e.message())),
    }
}

fn put_tray(engine: &SimEngine, body: &[u8]) -> (u16, String) {
    let obj = match parse_object(body) {
        Ok(v) => v,
        Err(e) => return (400, error_json(&e)),
    };
    let bypass = match obj.get("bypass") {
        Some(v) => match v.as_bool() {
            Some(b) => Some(b),
            None => return (400, error_json("bypass must be a boolean")),
        },
        None => None,
    };
    let launch = match obj.get("launch_at_startup") {
        Some(v) => match v.as_bool() {
            Some(b) => Some(b),
            None => return (400, error_json("launch_at_startup must be a boolean")),
        },
        None => None,
    };
    match engine.put_tray(bypass, launch) {
        Ok(v) => (200, v.stringify()),
        Err(e) => (400, error_json(&e.message())),
    }
}

fn post_fault(engine: &SimEngine, body: &[u8]) -> (u16, String) {
    let obj = match parse_object(body) {
        Ok(v) => v,
        Err(e) => return (400, error_json(&e)),
    };
    let name = obj
        .get("fault")
        .or_else(|| obj.get("name"))
        .and_then(|v| v.as_str());
    let Some(name) = name else {
        return (400, error_json("fault is required"));
    };
    let Some(fault) = Fault::parse(name) else {
        return (400, error_json("unknown fault"));
    };
    match engine.inject_fault(fault) {
        Ok(v) => (200, v.stringify()),
        Err(e) => (400, error_json(&e)),
    }
}

fn put_state(engine: &SimEngine, body: &[u8]) -> (u16, String) {
    let before = engine.snapshot().stringify();
    let obj = match parse_object(body) {
        Ok(v) => v,
        Err(e) => return (400, error_json(&e)),
    };
    let map = obj.as_obj().unwrap();
    if map.len() != 1 {
        let _ = before;
        return (400, error_json("PUT /api/sim/state accepts exactly {\"fixture\":...}"));
    }
    let fixture = match map.get("fixture").and_then(|v| v.as_str()).and_then(Fixture::parse) {
        Some(f) => f,
        None => return (400, error_json("unknown fixture")),
    };
    match engine.load_fixture(fixture) {
        Ok(v) => (200, v.stringify()),
        Err(e) => (400, error_json(&e)),
    }
}

fn parse_object(body: &[u8]) -> Result<Json, String> {
    if body.len() > MAX_BODY {
        return Err("body exceeds 64 KiB".into());
    }
    let text = std::str::from_utf8(body).map_err(|_| "body must be UTF-8".to_string())?;
    if text.trim().is_empty() {
        return Err("body must be a JSON object".into());
    }
    let value = json::parse(text).map_err(|_| "invalid JSON".to_string())?;
    if value.as_obj().is_none() {
        return Err("body must be a JSON object".into());
    }
    Ok(value)
}

/// Accept an empty, whitespace-only, or `{}` body; reject all others with HTTP 400 JSON.
fn require_empty_body(body: &[u8], action: &str) -> Result<(), (u16, String)> {
    if body.len() <= MAX_BODY && std::str::from_utf8(body).is_ok_and(|s| s.trim().is_empty()) {
        return Ok(());
    }
    match parse_object(body) {
        Ok(obj) if obj.as_obj().is_some_and(|map| map.is_empty()) => Ok(()),
        Ok(_) => Err((400, error_json(&format!("installer {action} takes no arguments")))),
        Err(e) => Err((400, error_json(&e))),
    }
}

fn error_json(message: &str) -> String {
    let mut obj = Json::obj();
    obj.as_obj_mut()
        .unwrap()
        .insert("error".into(), json::s(message));
    obj.stringify()
}

fn write_response(stream: &mut TcpStream, status: u16, body: &str) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        409 => "Conflict",
        _ => "Error",
    };
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpStream;

    fn test_server() -> (Arc<SimEngine>, std::net::SocketAddr) {
        let engine = Arc::new(SimEngine::new());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let engine_thread = Arc::clone(&engine);
        thread::spawn(move || serve(listener, engine_thread));
        thread::sleep(Duration::from_millis(50));
        (engine, addr)
    }

    const INVALID_INSTALLER_BODIES: &[&[u8]] = &[
        b"{",
        b"[]",
        b"null",
        b"42",
        br#""arg""#,
        br#""<script>alert(1)</script>""#,
        br#"{"args":[]}"#,
        br#"{"evil":true}"#,
        &[0xff],
    ];

    const VALID_INSTALLER_BODIES: &[Option<&[u8]>] = &[None, Some(b"  \n"), Some(b"{}")];

    fn assert_rejects_installer_bodies(engine: &SimEngine, addr: std::net::SocketAddr, path: &str) {
        let before = engine.snapshot().stringify();
        let installer = engine.installer_status().stringify();
        for body in INVALID_INSTALLER_BODIES {
            let response = http(addr, "POST", path, Some(body));
            assert!(response.starts_with("HTTP/1.1 400"), "{path} {body:?}: {response}");
            assert!(response.contains("\"error\":"), "{path} {body:?}: {response}");
            assert_eq!(engine.snapshot().stringify(), before);
            assert_eq!(engine.installer_status().stringify(), installer);
        }
    }

    #[test]
    fn installer_start_accepts_only_empty_arguments() {
        let (engine, addr) = test_server();
        let installer = engine.installer_status().stringify();
        assert_rejects_installer_bodies(&engine, addr, "/api/installer/start");
        for body in VALID_INSTALLER_BODIES {
            let response = http(addr, "POST", "/api/installer/start", *body);
            assert!(response.starts_with("HTTP/1.1 200"), "{response}");
            assert_ne!(engine.installer_status().stringify(), installer);
            assert_eq!(
                engine.installer_status().get("stage").and_then(|v| v.as_str()),
                Some("complete")
            );
            engine.installer_reset();
        }
    }

    #[test]
    fn installer_reset_accepts_only_empty_arguments() {
        let (engine, addr) = test_server();
        engine.installer_start().unwrap();
        assert_rejects_installer_bodies(&engine, addr, "/api/installer/reset");
        for body in VALID_INSTALLER_BODIES {
            let response = http(addr, "POST", "/api/installer/reset", *body);
            assert!(response.starts_with("HTTP/1.1 200"), "{response}");
            assert_eq!(
                engine.installer_status().get("stage").and_then(|v| v.as_str()),
                Some("idle")
            );
            engine.installer_start().unwrap();
        }
    }

    #[test]
    fn installer_launch_accepts_only_empty_arguments() {
        let (engine, addr) = test_server();
        let idle_snapshot = engine.snapshot().stringify();
        let idle_installer = engine.installer_status().stringify();
        for body in VALID_INSTALLER_BODIES {
            let response = http(addr, "POST", "/api/installer/launch", *body);
            assert!(response.starts_with("HTTP/1.1 400"), "{response}");
            assert_eq!(engine.snapshot().stringify(), idle_snapshot);
            assert_eq!(engine.installer_status().stringify(), idle_installer);
        }
        engine.installer_start().unwrap();
        assert_rejects_installer_bodies(&engine, addr, "/api/installer/launch");
        for body in VALID_INSTALLER_BODIES {
            engine.installer_reset();
            engine.installer_start().unwrap();
            let response = http(addr, "POST", "/api/installer/launch", *body);
            assert!(response.starts_with("HTTP/1.1 200"), "{response}");
            assert_eq!(
                engine.installer_status().get("launched").and_then(|v| v.as_bool()),
                Some(true)
            );
        }
    }

    #[test]
    fn http_smoke() {
        let (_, addr) = test_server();
        let health = http(addr, "GET", "/api/health", None);
        assert!(health.starts_with("HTTP/1.1 200"), "{health}");
        assert!(health.contains("\"ok\":true"), "{health}");

        let devices = http(addr, "GET", "/api/devices", None);
        assert!(devices.starts_with("HTTP/1.1 200"), "{devices}");
        assert!(devices.contains("AI-01"), "{devices}");

        let baseline = snapshot_body(&http(addr, "GET", "/api/sim/state", None));

        let huge = "x".repeat(70 * 1024);
        let oversized = format!("{{\"preset_name\":\"{huge}\"}}");
        let over = http(addr, "PUT", "/api/eq", Some(oversized.as_bytes()));
        assert!(over.starts_with("HTTP/1.1 400"), "{over}");
        assert_eq!(snapshot_body(&http(addr, "GET", "/api/sim/state", None)), baseline);

        let non_object = http(addr, "PUT", "/api/eq", Some(b"[1,2,3]"));
        assert!(non_object.starts_with("HTTP/1.1 400"), "{non_object}");
        assert_eq!(snapshot_body(&http(addr, "GET", "/api/sim/state", None)), baseline);

        let bad_json = http(addr, "PUT", "/api/eq", Some(b"{"));
        assert!(bad_json.starts_with("HTTP/1.1 400"), "{bad_json}");
        assert_eq!(snapshot_body(&http(addr, "GET", "/api/sim/state", None)), baseline);

        let wrong_type = http(addr, "PUT", "/api/eq", Some(br#"{"preamp":"loud"}"#));
        assert!(wrong_type.starts_with("HTTP/1.1 400"), "{wrong_type}");
        assert_eq!(snapshot_body(&http(addr, "GET", "/api/sim/state", None)), baseline);

        let mut bands = String::from("{\"mode\":\"Variable\",\"bands\":[");
        for i in 0..65 {
            if i > 0 {
                bands.push(',');
            }
            bands.push_str("{\"freq\":1000,\"gain\":0,\"q\":1.41}");
        }
        bands.push_str("]}");
        let too_many = http(addr, "PUT", "/api/eq", Some(bands.as_bytes()));
        assert!(too_many.starts_with("HTTP/1.1 400"), "{too_many}");
        assert_eq!(snapshot_body(&http(addr, "GET", "/api/sim/state", None)), baseline);

        let long_preset = format!("{{\"preset_name\":\"{}\"}}", "p".repeat(65));
        let preset = http(addr, "PUT", "/api/eq", Some(long_preset.as_bytes()));
        assert!(preset.starts_with("HTTP/1.1 400"), "{preset}");
        assert_eq!(snapshot_body(&http(addr, "GET", "/api/sim/state", None)), baseline);

        for body in [
            br#"{"preset_name":"n\nInclude:evil.txt"}"#.as_slice(),
            br#"{"preset_name":"n\u000aInclude:evil.txt"}"#.as_slice(),
            br#"{"preset_name":"n\rInclude:evil.txt"}"#.as_slice(),
            br#"{"preset_name":"n\tBass"}"#.as_slice(),
        ] {
            let rejected = http(addr, "PUT", "/api/eq", Some(body));
            assert!(rejected.starts_with("HTTP/1.1 400"), "{rejected}");
            assert_eq!(
                snapshot_body(&http(addr, "GET", "/api/sim/state", None)),
                baseline
            );
        }

        let unknown_mode = http(
            addr,
            "POST",
            "/api/apply",
            Some(br#"{"device_id":"AI-01","mode":"nope"}"#),
        );
        assert!(unknown_mode.starts_with("HTTP/1.1 400"), "{unknown_mode}");
        assert_eq!(snapshot_body(&http(addr, "GET", "/api/sim/state", None)), baseline);

        let bad_attach = http(
            addr,
            "POST",
            "/api/apply",
            Some(br#"{"device_id":"AI-01","attach":"yes"}"#),
        );
        assert!(bad_attach.starts_with("HTTP/1.1 400"), "{bad_attach}");
        assert_eq!(snapshot_body(&http(addr, "GET", "/api/sim/state", None)), baseline);

        let long_id = format!("{{\"device_id\":\"{}\",\"attach\":true}}", "d".repeat(257));
        let device = http(addr, "POST", "/api/apply", Some(long_id.as_bytes()));
        assert!(device.starts_with("HTTP/1.1 400"), "{device}");
        assert_eq!(snapshot_body(&http(addr, "GET", "/api/sim/state", None)), baseline);

        let nested = format!("{{\"preamp\":{}}}", "[".repeat(40) + &"]".repeat(40));
        let deep = http(addr, "PUT", "/api/eq", Some(nested.as_bytes()));
        assert!(deep.starts_with("HTTP/1.1 400"), "{deep}");
        let health_after = http(addr, "GET", "/api/health", None);
        assert!(health_after.starts_with("HTTP/1.1 200"), "{health_after}");
        assert_eq!(snapshot_body(&http(addr, "GET", "/api/sim/state", None)), baseline);

        let unknown = http(
            addr,
            "POST",
            "/api/apply",
            Some(br#"{"device_id":"NOPE","attach":true}"#),
        );
        assert!(unknown.starts_with("HTTP/1.1 404"), "{unknown}");

        for fixture in ["default", "empty", "prior"] {
            let clean = snapshot_body(&http(
                addr,
                "PUT",
                "/api/sim/state",
                Some(format!("{{\"fixture\":\"{fixture}\"}}").as_bytes()),
            ));
            let _ = http(
                addr,
                "PUT",
                "/api/eq",
                Some(br#"{"enabled":true,"preamp":-3.5,"mode":"Band15","preset_name":"Bass Boost","bands":[{"freq":25,"gain":3,"q":1.41},{"freq":40,"gain":0,"q":1.41},{"freq":63,"gain":0,"q":1.41},{"freq":100,"gain":0,"q":1.41},{"freq":160,"gain":0,"q":1.41},{"freq":250,"gain":0,"q":1.41},{"freq":400,"gain":0,"q":1.41},{"freq":630,"gain":0,"q":1.41},{"freq":1000,"gain":0,"q":1.41},{"freq":1600,"gain":0,"q":1.41},{"freq":2500,"gain":0,"q":1.41},{"freq":4000,"gain":0,"q":1.41},{"freq":6300,"gain":0,"q":1.41},{"freq":10000,"gain":0,"q":1.41},{"freq":16000,"gain":0,"q":1.41}]}"#),
            );
            for fault in [
                "uac_cancel",
                "service_lock",
                "all_modes_fail",
                "installer_present",
                "installer_failure",
                "endpoint_removed",
                "write_failure",
            ] {
                let injected = http(
                    addr,
                    "POST",
                    "/api/sim/fault",
                    Some(format!("{{\"fault\":\"{fault}\"}}").as_bytes()),
                );
                assert!(injected.starts_with("HTTP/1.1 200"), "{injected}");
            }
            let reset1 = snapshot_body(&http(
                addr,
                "PUT",
                "/api/sim/state",
                Some(format!("{{\"fixture\":\"{fixture}\"}}").as_bytes()),
            ));
            let reset2 = snapshot_body(&http(
                addr,
                "PUT",
                "/api/sim/state",
                Some(format!("{{\"fixture\":\"{fixture}\"}}").as_bytes()),
            ));
            assert_eq!(reset1, clean, "first reset of {fixture}");
            assert_eq!(reset2, clean, "second reset of {fixture}");
            assert!(reset1.contains("\"faults\":[]"), "{reset1}");
            assert!(reset1.contains("\"trace\":[]"), "{reset1}");
            if fixture == "empty" {
                assert!(!reset1.contains("AI-01"), "{reset1}");
            }
        }

        let after_prior = snapshot_body(&http(addr, "GET", "/api/sim/state", None));
        let unknown_fixture = http(addr, "PUT", "/api/sim/state", Some(br#"{"fixture":"nope"}"#));
        assert!(unknown_fixture.starts_with("HTTP/1.1 400"), "{unknown_fixture}");
        assert_eq!(
            snapshot_body(&http(addr, "GET", "/api/sim/state", None)),
            after_prior
        );
        let extra = http(
            addr,
            "PUT",
            "/api/sim/state",
            Some(br#"{"fixture":"default","extra":1}"#),
        );
        assert!(extra.starts_with("HTTP/1.1 400"), "{extra}");
        assert_eq!(
            snapshot_body(&http(addr, "GET", "/api/sim/state", None)),
            after_prior
        );
    }

    #[test]
    fn put_eq_protects_bypassed_curve() {
        use eqapo_core::config::parse_config;

        let (engine, addr) = test_server();
        let put = |body: &str| http(addr, "PUT", "/api/eq", Some(body.as_bytes()));
        let bands = vec![r#"{"freq":200,"gain":5}"#; 15].join(",");
        for field in ["enabled=true", "mode=Variable"] {
            let raw = format!(
                r#"{{"enabled":false,"preset_name":"room{}{}","bands":[{bands}]}}"#,
                '\u{00a0}', field
            );
            assert!(put(&raw).starts_with("HTTP/1.1 200"));
            let cfg = parse_config(std::str::from_utf8(&engine.config_bytes()).unwrap());
            assert!(!cfg.enabled);
            assert_eq!(cfg.mode.as_str(), "Band15");
            assert_eq!(cfg.preset_name, format!("room {field}"));
            assert_eq!(cfg.bands[0].gain, 5.0);
        }
        let before = engine.config_bytes();
        for (mode, counts) in [("Band15", [0, 1, 14, 16, 31]), ("Band31", [0, 1, 30, 32, 64])] {
            for count in counts {
                let bands = vec![r#"{"freq":200,"gain":3}"#; count].join(",");
                let raw = format!(r#"{{"mode":"{mode}","bands":[{bands}]}}"#);
                assert!(put(&raw).starts_with("HTTP/1.1 400"), "{mode} {count}");
                assert_eq!(engine.config_bytes(), before);
            }
        }
    }

    fn snapshot_body(response: &str) -> String {
        response
            .split("\r\n\r\n")
            .nth(1)
            .unwrap_or("")
            .to_string()
    }

    fn http(addr: std::net::SocketAddr, method: &str, path: &str, body: Option<&[u8]>) -> String {
        let mut stream = TcpStream::connect(addr).unwrap();
        let payload = body.unwrap_or(&[]);
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload.len()
        );
        stream.write_all(req.as_bytes()).unwrap();
        if !payload.is_empty() {
            stream.write_all(payload).unwrap();
        }
        let _ = stream.shutdown(std::net::Shutdown::Write);
        let mut buf = Vec::new();
        let mut tmp = [0u8; 1024];
        loop {
            match stream.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => buf.extend_from_slice(&tmp[..n]),
                Err(_) if !buf.is_empty() => break,
                Err(err) => panic!("read failed: {err}"),
            }
            if let Some(header_end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&buf[..header_end]);
                let len = headers
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                if buf.len() >= header_end + 4 + len {
                    break;
                }
            }
        }
        String::from_utf8_lossy(&buf).into_owned()
    }
}
