use eqapo_win::{ *, installer::* };
use eqapo_core::json::{ self, Json };

#[test]
fn test_pipe_open_mode_includes_inbound_and_first_instance() {
    assert_eq!(PIPE_ACCESS_INBOUND, 0x0000_0001);
    assert_eq!(FILE_FLAG_FIRST_PIPE_INSTANCE, 0x0008_0000);
    assert_eq!(
        TEST_PIPE_OPEN_MODE & PIPE_ACCESS_INBOUND,
        PIPE_ACCESS_INBOUND
    );
    assert_eq!(
        TEST_PIPE_OPEN_MODE & FILE_FLAG_FIRST_PIPE_INSTANCE,
        FILE_FLAG_FIRST_PIPE_INSTANCE
    );
    assert_eq!(TEST_PIPE_OPEN_MODE, 0x0008_0001);
}

#[test]
fn invalid_requests_never_reach_the_backend() {
    let mut calls = 0;
    for (method, route, body) in [
        ("PUT", "eq", "[]"),
        ("PUT", "eq", "null"),
        ("PUT", "eq", &" ".repeat(65537)),
        ("PUT", "eq", r#"{"config_path":"C:/other"}"#),
        ("PUT", "eq", &format!(r#"{{"preset_name":"{}"}}"#, "x".repeat(65))),
        (
            "PUT",
            "eq",
            &format!(r#"{{"bands":[{}]}}"#, vec![r#"{"freq":32,"gain":1}"#;65].join(",")),
        ),
        ("POST", "apply", r#"{"device_id":"../other"}"#),
        ("POST", "apply", r#"{"device_id":"AI-01","flags":{"unknown":true}}"#),
        ("POST", "apply", r#"{"device_id":"AI-01","flags":{"install_pre_mix":1}}"#),
        ("POST", "apply", &format!(r#"{{"device_id":"{}"}}"#, "a".repeat(257))),
        ("POST", "apply", "{}"),
        ("POST", "installer/start", "{}"),
        ("GET", "installer/status", "{}"),
        ("POST", "installer/reset", "{}"),
        ("POST", "installer/launch", "{}"),
        ("POST", "sim/fault", "{}"),
        ("GET", "sim/state", "{}"),
        ("PUT", "sim/state", "{}"),
    ] {
        let (status, value) = dispatch(method, &format!("/api/{route}"), body, |_| {
            calls += 1;
            Ok(Json::Null)
        });
        assert_eq!(status, 400, "{route}");
        assert!(value.get("error").is_some());
    }
    assert_eq!(calls, 0);
}

#[test]
fn tray_discards_paths() {
    let (_, v) = dispatch(
        "PUT",
        "/api/tray",
        r#"{"path":"evil.exe","launch_at_startup":true}"#,
        |op| {
            assert!(matches!(op, Request::Tray(None, Some(true))));
            Ok(json::b(true))
        }
    );
    assert_eq!(v, json::b(true));
}
use std::{fs, path::{Path, PathBuf}};

struct Fake {
    root: PathBuf,
    values: [Option<String>; 3],
    denied: bool,
    check: fn(&Path) -> Result<(), String>,
    probe: fn(&Path) -> std::io::Result<fs::Metadata>,
    skip: Option<bool>,
    leave_missing: bool,
    digests: [u8; 4],
    events: Vec<&'static str>,
    fail: i32,
}

impl Worker for Fake {
    fn present(&self) -> Result<bool, String> {
        lookup_apo(&self.root, |name| {
            if self.denied { return Err("Registry access denied".into()); }
            let index = match name {
                "InstallPath" => 0, "" => 1, "ConfigPath" => 2, _ => unreachable!(),
            };
            Ok(self.values[index].clone())
        }, self.check, self.probe)
    }

    fn digest(&self, p: Payload) -> Result<Digest, String> {
        Ok([self.digests[p as usize]; 32])
    }

    fn setup(&mut self, skip: bool) -> Result<i32, String> {
        self.skip = Some(skip);
        if !skip {
            self.events.push("/S");
            if self.values.iter().all(|v| v.as_ref().is_none_or(|s| s.trim().is_empty())) {
                self.values[0] = Some(self.root.join("APO").display().to_string());
            }
            if !self.leave_missing {
                fs::write(self.root.join("APO/EqualizerAPO.dll"), []).unwrap();
            }
            if self.fail == 0 && !self.present()? {
                return Err("APO installation was not detected".into());
            }
        }
        self.events.push("install");
        Ok(self.fail)
    }

    fn launch(&mut self) -> Result<(), String> {
        self.events.push("--wizard");
        Ok(())
    }
}

fn plan() -> BundleInstallPlan {
    BundleInstallPlan::new([[1; 32]; 4])
}

fn worker() -> Fake {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let root = std::env::temp_dir().join(format!("apo-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    fs::create_dir(&root).unwrap();
    let dir = root.join("APO");
    fs::create_dir(&dir).unwrap();
    Fake {
        root, values: [Some(dir.display().to_string()), None, None],
        denied: false, check: check_path, probe: |p| fs::symlink_metadata(p),
        skip: None, leave_missing: false, digests: [1; 4], events: vec![], fail: 0,
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

#[test]
fn bad_worker_or_payload_never_elevates() {
    for i in 0..4 {
        let mut w = worker();
        w.digests[i] = 2;
        let mut p = plan();
        assert!(p.start(&mut w, |_| {}).is_err());
        assert!(p.launch(&mut w).is_err());
        assert!(w.events.is_empty());
    }
}

#[test]
fn failure_retry_abort_and_single_launch() {
    let mut w = worker();
    let mut p = plan();
    p.abort();
    assert!(p.start(&mut w, |_| {}).is_err());
    assert!(w.events.is_empty());
    p.reset();
    w.fail = 42;
    assert!(p.start(&mut w, |_| {}).is_err());
    assert_eq!(p.status.exit_code, Some(42));
    assert!(p.launch(&mut w).is_err());
    w.fail = 0;
    p.reset();
    let mut events = Vec::new();
    p.start(&mut w, |s| events.push((s.sequence, s.progress))).unwrap();
    assert!(events.windows(2).all(|x| x[0].0 < x[1].0 && x[0].1 <= x[1].1));
    assert_eq!(events.last().unwrap().1, 100);
    p.launch(&mut w).unwrap();
    assert!(p.launch(&mut w).is_err());
    assert_eq!(w.events, ["/S", "install", "install", "--wizard"]);
}

#[test]
fn fresh_and_existing() {
    for source in 0..3 {
        for present in [true, false] {
            for fail in [0, 24] {
                let mut w = worker();
                w.values = [Some(" ".into()), Some("".into()), None];
                let dir = w.root.join("APO");
                let selected = if source == 2 { dir.join("config") } else { dir.clone() };
                w.values[source] = Some(format!("{}/", selected.display()));
                if source < 2 {
                    w.values[source + 1] = Some("untrusted".into());
                }
                if present {
                    std::fs::write(dir.join("EqualizerAPO.dll"), []).unwrap();
                }
                w.fail = fail;
                let mut p = plan();
                let mut stages = Vec::new();
                let result = p.start(&mut w, |s| stages.push((s.stage, s.present)));
                assert_eq!(stages[1], (if present { "installing_app" } else { "installing_apo" }, present));
                assert_eq!(w.skip, Some(present));
                assert_eq!(w.events.contains(&"/S"), !present);
                if fail == 0 {
                    result.unwrap();
                    assert_eq!(p.status.stage, "complete");
                    assert!(w.present().unwrap());
                } else {
                    assert_eq!(result.unwrap_err(), "Setup exited with code 24");
                    assert_eq!(p.status.exit_code, Some(24));
                    assert_eq!(p.status.present, present);
                }
            }
        }
    }
}

#[test]
fn absent_or_stale_registry_cannot_pass_recheck() {
    for value in [None, Some("   "), Some("APO")] {
        for missing in [true, false] {
            let mut w = worker();
            if value != Some("APO") {
                w.values[0] = value.map(String::from);
            }
            w.leave_missing = missing;
            let mut p = plan();
            let result = p.start(&mut w, |_| {});
            assert_eq!(w.skip, Some(false));
            if missing {
                assert_eq!(result.unwrap_err(), "APO installation was not detected");
                assert_eq!(w.events, ["/S"]);
                assert!(!p.status.present);
            } else {
                result.unwrap();
                assert_eq!(w.events, ["/S", "install"]);
                assert!(w.present().unwrap());
            }
        }
    }
}

fn refused(mut w: Fake) {
    let mut p = plan();
    assert!(p.start(&mut w, |_| {}).is_err());
    assert_eq!(w.skip, None);
    assert!(w.events.is_empty());
}

#[test]
fn unsafe_paths_and_inspection_errors_stop_setup() {
    for (source, suffix) in [(0, "APO/../other"), (1, "APO:stream"), (2, "APO/config:stream"),
                             (2, "APO/.."), (0, "../outside")] {
        let mut w = worker();
        w.values = Default::default();
        w.values[source] = Some(w.root.join(suffix).display().to_string());
        w.check = |_| panic!("unsafe registry path reached check_path");
        refused(w);
    }
    let mut w = worker();
    w.values[0] = Some(format!("{}-other/APO", w.root.display()));
    refused(w);

    let mut w = worker();
    w.check = |path| {
        assert!(path.ends_with("APO/EqualizerAPO.dll"));
        Err("Reparse point refused".into())
    };
    w.probe = |_| panic!("probe after refusal");
    refused(w);

    let mut w = worker();
    w.denied = true;
    refused(w);

    let mut w = worker();
    w.probe = |_| Err(std::io::ErrorKind::PermissionDenied.into());
    refused(w);
}

#[test]
fn directory_is_not_a_dll() {
    let w = worker();
    std::fs::create_dir(w.root.join("APO/EqualizerAPO.dll")).unwrap();
    assert!(!w.present().unwrap());
}

#[cfg(unix)]
#[test]
fn linked_config_stops_setup_even_with_a_regular_dll() {
    let outside = worker();
    for suffix in ["", "/"] {
        let mut w = worker();
        let config = w.root.join("APO/config");
        std::os::unix::fs::symlink(&outside.root, &config).unwrap();
        fs::write(w.root.join("APO/EqualizerAPO.dll"), []).unwrap();
        w.values = [None, None, Some(format!("{}{suffix}", config.display()))];
        w.probe = |_| panic!("probe after linked ConfigPath");
        assert_eq!(w.present(), Err("Reparse point refused".into()));
        refused(w);
    }
}

#[cfg(unix)]
#[test]
fn directory_and_leaf_links_stop_setup() {
    for leaf in [true, false] {
        let mut w = worker();
        let dir = w.root.join("APO");
        if leaf {
            std::os::unix::fs::symlink("missing", dir.join("EqualizerAPO.dll")).unwrap();
        } else {
            let link = w.root.join("redirect");
            std::os::unix::fs::symlink(dir, &link).unwrap();
            w.values[0] = Some(link.display().to_string());
        }
        w.probe = |_| panic!("probe through link");
        refused(w);
    }
}

#[test]
fn helper_rejects_setup_unknown_paths_and_malformed_operations() {
    let mut writes = 0;
    for (op, body) in [
        ("setup", "{}"),
        ("execute", "{}"),
        ("restore", r#"{"path":"evil"}"#),
        ("read", r#"{"ConfigPath":"evil"}"#),
        ("write", r#"{"config_path":"evil"}"#),
        ("apply", r#"{"attach":true}"#),
        ("apply", r#"{"device_id":"AI-01","mode":"invalid"}"#),
        ("wizard", r#"{"action":"start"}"#),
    ] {
        if audio_command(op, body).is_ok() {
            writes += 1;
        }
    }
    assert_eq!(writes, 0);
    assert!(matches!(audio_command("write", r#"{"preamp":-3}"#), Ok(AudioCommand::Write(_))));
}

#[test]
fn trusted_records_fail_closed_before_recovery() {
    let trusted = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";
    let writable = "O:BAD:P(A;OICI;FA;;;BA)(A;OICI;FW;;;BU)";
    let mut record = vec![7;32];
    record.extend(b"original");
    let digest = |v: &[u8]| Ok(if v == b"original" { [7; 32] } else { [8; 32] });
    assert_eq!(trusted_record(trusted, false, &record, digest).unwrap(), b"original");
    let mut writes = 0;
    for (acl, link) in [
        (writable, false),
        (trusted, true),
        ("O:BUD:(A;;FA;;;BA)", false),
        ("O:BAD:NO_ACCESS_CONTROL", false),
    ] {
        if trusted_record(acl, link, &record, digest).is_ok() {
            writes += 1;
        }
    }
    record[32] ^= 1;
    if trusted_record(trusted, false, &record, digest).is_ok() {
        writes += 1;
    }
    assert_eq!(writes, 0);
}

#[test]
fn each_mode_preserves_absences_and_applies_only_requested_slots() {
    use eqapo_core::registry::*;
    for (mode, pre, post) in [
        (ApoMode::LfxGfx, LFX, GFX),
        (ApoMode::SfxMfx, SFX, MFX),
        (ApoMode::SfxEfx, SFX, EFX),
    ] {
        let original = FxPropertiesSnapshot {
            device_id: "AI-04".into(),
            values: [
                (pre.into(), Some("child".into())),
                (post.into(), None),
                ("unrelated".into(), Some("keep".into())),
            ].into(),
            owner: "SYSTEM".into(),
            acl: "admin".into(),
            attached: false,
            mode,
            flags: Default::default(),
        };
        let mut f = TroubleshootingFlags::default();
        let v = hook_values(&original, mode, &f);
        assert_eq!(v[pre].as_deref(), Some(PREMIX_CLSID));
        assert_eq!(v[post].as_deref(), Some(POSTMIX_CLSID));
        assert_eq!(v[CHILD_LFX].as_deref(), Some("child"));
        assert_eq!(v[CHILD_GFX], None);
        f.install_post_mix = false;
        f.use_original_pre_mix = false;
        f.allow_silent_buffer_modification = true;
        let v = hook_values(&original, mode, &f);
        assert_eq!(v[post], None);
        assert_eq!(v[CHILD_LFX], None);
        assert_eq!(v["unrelated"].as_deref(), Some("keep"));
        assert_eq!(v["AllowSilentBufferModification"].as_deref(), Some("1"));
        assert_eq!(original.values[pre].as_deref(), Some("child"));
    }
}
#[cfg(windows)]
#[test]
fn bcrypt_known_answers_and_modified_payload() {
    assert_eq!(
        sha256(b"").unwrap(),
        pin(Some("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")).unwrap()
    );
    let abc = pin(
        Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
    ).unwrap();
    assert_eq!(sha256(b"abc").unwrap(), abc);
    assert_ne!(sha256(b"abd").unwrap(), abc);
}

#[test]
fn audition_restores_original_gains_even_on_removal() {
    let dir = std::env::temp_dir().join(format!("eqapo-audition-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let config = dir.join("config.txt");
    let original = b"Preamp: -3 dB\r\nGraphicEQ: 100 4; 200 -2\r\n";
    std::fs::write(&config, original).unwrap();
    for enabled in [false, true] {
        let result = audition(&config, &dir, enabled, || {
            let text = std::fs::read_to_string(&config).unwrap();
            let cfg = eqapo_core::parse_config(&text);
            assert_eq!(cfg.enabled, enabled);
            assert_eq!(cfg.preamp, -12.0);
            let active = if enabled { "Preamp: -12.0 dB" } else { "Preamp: 0.0 dB" };
            assert!(text.lines().filter(|l| l.starts_with("Preamp:")).eq([active]));
            if enabled { Err("endpoint_removed".into()) } else { Ok(()) }
        });
        assert_eq!(result.is_err(), enabled);
        assert_eq!(std::fs::read(&config).unwrap(), original);
    }
    std::fs::remove_file(config).unwrap();
    std::fs::remove_file(dir.join("config.txt.bak")).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn removed_endpoint_never_reaches_elevation_or_the_default_device() {
    let mut launches = 0;
    for (operation, request) in [
        ("apply", r#"{"device_id":"AI-04"}"#),
        ("wizard", r#"{"action":"start","device_id":"AI-04"}"#),
    ] {
        let command = audio_command(operation, request).unwrap();
        let result = command.check_endpoint(|id| {
            assert_eq!(id, "AI-04");
            id == "AI-01"
        }).map(|_| launches += 1);
        assert_eq!(result.unwrap_err(), "endpoint_removed");
    }
    assert_eq!(launches, 0);
}

#[test]
fn install_storage_can_be_read_but_not_changed_by_users() {
    let allowed = "O:BAD:AI(A;ID;FA;;;SY)(A;ID;FA;;;BA)(A;ID;0x1200a9;;;BU)";
    assert!(protected_install_acl(allowed));
    assert!(!admin_acl(allowed));
    assert!(!protected_install_acl(&format!("{allowed}(A;ID;FW;;;BU)")));
    assert!(!protected_install_acl("O:BUD:AI(A;ID;FA;;;BA)"));
}

#[test]
fn journal_intent_and_original_bytes_are_bound_to_the_snapshot() {
    use eqapo_core::registry::*;
    let snapshot = FxPropertiesSnapshot {
        device_id: "AI-04".into(),
        values: [("slot".into(), None)].into(),
        owner: "SYSTEM".into(),
        acl: "admin".into(),
        attached: false,
        mode: ApoMode::LfxGfx,
        flags: Default::default(),
    };
    let raw = b"device=AI-04\nowner=SYSTEM\nacl=admin\nattached=false\nmode=LfxGfx\nexpect=true\nflags=11110\nval slot=<absent>\nconfig<<\noriginal\n>>\n";
    assert!(journal_matches(&snapshot, b"original", true, raw));
    assert!(!journal_matches(&snapshot, b"original", false, raw));
    assert!(!journal_matches(&snapshot, b"changed", true, raw));
}

#[test]
fn eq_boundary_accepts_exact_limits_and_never_dispatches_malformed_json() {
    let mut calls = 0;
    let exact = format!("{}{}", " ".repeat(65534), "{}");
    let bands = format!(r#"{{"mode":"Variable","bands":[{}]}}"#,
        vec![r#"{"freq":200,"gain":0}"#;64].join(","));
    for (raw, status) in [
        (r#""{}""#, 400), ("null", 400), (r#"{"preamp":01}"#, 400),
        (r#"{"preamp":-01}"#, 400), (r#"{"preamp":1.}"#, 400),
        (r#"{"preamp":1.e2}"#, 400), (r#"{"preamp":-.5}"#, 400),
        (&format!("{exact} "), 400), (&exact, 200), (&bands, 200),
        (r#"{"preset_name":"01. \"1.\" 日本語","preamp":-0.1e+2}"#, 200),
    ] {
        let before = calls;
        let result = dispatch("PUT", "/api/eq", raw, |_| {
            calls += 1;
            Ok(Json::Null)
        });
        assert_eq!(result.0, status, "body length {}", raw.len());
        assert_eq!(calls - before, usize::from(status == 200));
        assert_eq!(audio_command("write", raw).is_ok(), status == 200);
    }
}

#[test]
fn ipc_preserves_strings_and_distinguishes_missing_from_null() {
    for path in ["/api/eq", "/api/installer/start"] {
        let method = if path == "/api/eq" { "PUT" } else { "POST" };
        for value in [json::s("{}"), Json::Null, Json::Arr(vec![])] {
            let input = ipc_input(method, path, Some(value.stringify()));
            assert!(body(&input).is_err());
        }
    }
    assert!(body(&ipc_input("PUT", "/api/eq", None)).is_err());
    assert!(body(&ipc_input("GET", "/api/eq", None)).is_ok());
    assert!(body(&ipc_input("POST", "/api/installer/start", None)).is_ok());
}

#[test]
fn device_list_distinguishes_empty_missing_and_denied() {
    use eqapo_core::registry::*;
    let endpoints = vec![("render".into(), DeviceFlow::Playback, true),
                         ("mic".into(), DeviceFlow::Capture, false)];
    let list = collect_devices(Ok(endpoints.clone()), |id| {
        Ok((None, (id == "render").then(|| FxPropertiesSnapshot {
            device_id: id.into(), values: Default::default(), owner: "SYSTEM".into(),
            acl: "admin".into(), attached: true, mode: ApoMode::SfxEfx, flags: Default::default(),
        })))
    }).unwrap();
    assert_eq!(list.len(), 2);
    assert!(list[0].attached);
    assert_eq!(list[1].name, "mic");
    assert!(!list[1].attached);
    assert!(collect_devices(Ok(vec![]), |_| unreachable!()).unwrap().is_empty());
    assert!(collect_devices(Err("WASAPI".into()), |_| unreachable!()).is_err());
    let error = collect_devices(Ok(endpoints), |id| {
        if id == "mic" { Err("access denied".into()) } else { Ok((None,None)) }
    }).unwrap_err();
    assert_eq!(error, "mic: access denied");
}

mod recovery {
    use super::*;
    use eqapo_core::{apply_with_rollback, audio_service::AudioHost, registry::*, AudioError, EqConfig};
    use std::{fs, path::{Path, PathBuf}};

    const ID: &str = "{0.0.0.00000000}.{00000000-0000-0000-0000-000000000004}";

    fn directory(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("eqapo-{name}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        path
    }

    #[test]
    fn invalid_fixed_curves_never_reach_native_write() {
        use eqapo_core::config::atomic_write_config;

        let dir = directory("invalid-bands");
        let path = dir.join("config.txt");
        let mut cfg = EqConfig::flat_15();
        cfg.enabled = false;
        cfg.bands[0].gain = 5.0;
        atomic_write_config(&path, &cfg, &dir).unwrap();
        let before = fs::read(&path).unwrap();
        for (mode, counts) in [("Band15", [0, 1, 14, 16, 31]), ("Band31", [0, 1, 30, 32, 64])] {
            for count in counts {
                let bands = vec![r#"{"freq":200,"gain":3}"#; count].join(",");
                let raw = format!(r#"{{"mode":"{mode}","bands":[{bands}]}}"#);
                let result = dispatch("PUT", "/api/eq", &raw, |_| panic!("unexpected write"));
                assert_eq!(result.0, 400, "{mode} {count}");
                assert_eq!(fs::read(&path).unwrap(), before);
                assert!(audio_command("write", &raw).is_err(), "{mode} {count}");
                assert_eq!(fs::read(&path).unwrap(), before);
            }
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn legacy_bypass_can_be_disabled_from_tray() {
        use eqapo_core::config::{parse_config, BandMode};
        use eqapo_core::sim::eq_to_json;

        let mut cfg = parse_config("# EqApoModern enabled=false mode=Band31 preset=flat\nPreamp: 0.0 dB\n");
        let payload = tray_write_payload(eq_to_json(&cfg, 1), false).unwrap();
        let AudioCommand::Write(next) = audio_command("write", &payload).unwrap() else {
            panic!("expected EQ write");
        };
        assert!(next.enabled);
        assert_eq!(next.mode, BandMode::Band31);
        assert_eq!(next.bands.len(), 31);

        cfg.bands.truncate(15);
        let invalid = tray_write_payload(eq_to_json(&cfg, 1), false).unwrap();
        assert!(audio_command("write", &invalid).is_err());
    }

    #[test]
    fn tray_writes_latest_bypassed_edit_after_reload() {
        use eqapo_core::config::{atomic_write_config, parse_config, Band, BandMode};
        use eqapo_core::sim::eq_to_json;

        assert_eq!(tray_write_payload(Json::Null, true).unwrap_err(), "Invalid EQ");
        for mode in [BandMode::Band15, BandMode::Band31, BandMode::Variable] {
            let dir = directory(mode.as_str());
            let path = dir.join("config.txt");
            fs::write(&path, "Include: custom.txt\n").unwrap();
            let mut cfg = EqConfig { mode, bands: vec![], preamp: -2.0, ..EqConfig::flat_15() };
            cfg.clamp();
            cfg.bands[0].gain = 5.0;
            if mode == BandMode::Variable {
                cfg.bands.push(Band::clamped(2500.0, -3.0, 2.25));
            }
            atomic_write_config(&path, &cfg, &dir).unwrap();
            let write = |eq, bypass| {
                let payload = tray_write_payload(eq, bypass).unwrap();
                let AudioCommand::Write(next) = audio_command("write", &payload).unwrap() else {
                    panic!("expected EQ write");
                };
                atomic_write_config(&path, &next, &dir).unwrap();
                fs::read_to_string(&path).unwrap()
            };
            let active = fs::read_to_string(&path).unwrap();
            let disabled = write(eq_to_json(&parse_config(&active), 1), true);
            cfg.enabled = false;
            assert_eq!(parse_config(&disabled), cfg);
            cfg.preamp = -6.5;
            let edited = write(eq_to_json(&cfg, 2), true);
            for (text, preamp) in [(&disabled, "-2.0"), (&edited, "-6.5")] {
                let lines: Vec<_> = text.lines().filter(|l| !l.starts_with('#')).collect();
                assert_eq!(lines, ["Preamp: 0.0 dB", "Include: custom.txt"]);
                assert!(text.contains(&format!("# EqApoSaved Preamp: {preamp} dB\n")));
                assert_eq!(text.matches("# EqApoModern ").count(), 1);
                assert_eq!(text.matches("# EqApoSaved ").count(), if mode == BandMode::Variable { 3 } else { 2 });
            }
            let reloaded = parse_config(&edited);
            assert_eq!(reloaded, cfg);
            let restored = write(eq_to_json(&reloaded, 3), false);
            assert_eq!(restored, active.replace("Preamp: -2.0 dB", "Preamp: -6.5 dB"));
            assert!(restored.lines().any(|l| l == "Preamp: -6.5 dB"));
            let count = |prefix: &str| restored.lines().filter(|l| l.starts_with(prefix)).count();
        assert_eq!(count("Include: custom.txt"), 1);
        assert_eq!(count("Preamp:"), 1);
        assert_eq!(count("GraphicEQ:"), usize::from(mode != BandMode::Variable));
        assert_eq!(count("Filter:"), if mode == BandMode::Variable { 2 } else { 0 });
        assert!(!restored.contains("# EqApoSaved "));
            assert_eq!(restored.matches("# EqApoModern ").count(), 1);
            cfg.enabled = true;
            assert_eq!(parse_config(&restored), cfg);
            fs::remove_dir_all(dir).unwrap();
        }
    }

    struct Device {
        state: PathBuf,
        attached: bool,
    }

    impl ApoRegistryBackend for Device {
        fn list_devices(&self) -> Vec<AudioDevice> { unreachable!() }
        fn snapshot(&self, id: &str) -> Result<FxPropertiesSnapshot, String> {
            assert_eq!(id, ID);
            Ok(FxPropertiesSnapshot {
                device_id: id.into(), values: Default::default(), owner: "SYSTEM".into(),
                acl: "admin".into(), attached: self.attached, mode: ApoMode::LfxGfx,
                flags: Default::default(),
            })
        }
        fn apply(&mut self, id: &str, _: ApoMode, _: &TroubleshootingFlags) -> Result<(), String> {
            let original = &attach_files(&self.state, id)[0];
            if !original.exists() { fs::write(original, b"original hook").unwrap(); }
            self.attached = true;
            Ok(())
        }
        fn restore(&mut self, s: &FxPropertiesSnapshot) -> Result<(), String> {
            self.attached = s.attached;
            Ok(())
        }
        fn verify_hook(&self, _: &str, expected: bool) -> Result<(), String> {
            assert_eq!(self.attached, expected);
            Ok(())
        }
        fn detach(&mut self, _: &str) -> Result<(), String> {
            self.attached = false;
            Ok(())
        }
    }

    struct Audio(Reload);
    impl AudioHost for Audio {
        fn restart_audio_stack(&mut self, _: &str) -> Result<(), AudioError> { Ok(()) }
        fn services_running(&self) -> bool { true }
        fn apo_loaded(&self, id: &str) -> bool {
            assert_eq!(id, ID);
            self.0.loaded(&TroubleshootingFlags::default())
        }
        fn device_present(&self, id: &str) -> bool { id == ID }
        fn uac_allowed(&mut self) -> Result<(), AudioError> { Ok(()) }
    }

    fn apply(device: &mut Device, audio: &mut Audio, attach: bool) -> Result<(), AudioError> {
        let state = device.state.clone();
        apply_with_rollback(device, audio, &state.join("config.txt"), &state, ID,
            ApoMode::LfxGfx, &TroubleshootingFlags::default(), attach, &EqConfig::flat_15())
    }

    fn notify(audio: &mut Audio, id: &str, stage: &str, phase: &str) {
        let guid = id.rsplit_once('.').unwrap().1;
        audio.0.observe(ID, &format!(r#"{{"deviceGuid":"{guid}", "stage":"{stage}", "phase":"{phase}"}}"#));
    }

    fn restore(state: &Path, existed: [bool; 2]) -> Result<(), String> {
        let seal = state.join("wizard.original");
        let original = fs::read(&seal).unwrap();
        let config = state.join("config.txt");
        fs::write(&config, &original).unwrap();
        assert_eq!(fs::read(config).unwrap(), original);
        finish_recovery(&seal, Some((ID, existed))).map_err(|e| e.to_string())
    }

    #[test]
    fn missing_reload_rolls_back_even_with_running_services_and_matching_hook() {
        let state = directory("reload");
        let mut device = Device { state: state.clone(), attached: false };
        let mut audio = Audio(Reload::default());
        let config = state.join("config.txt");
        fs::write(&config, b"before").unwrap();
        let seal = state.join("transaction");
        fs::write(&seal, b"sealed").unwrap();
        let existed = existing_backups(&state, ID).unwrap();
        notify(&mut audio, ID, "PreMix", "Initialize");
        notify(&mut audio, ID, "PostMix", "ChildAPO");
        notify(&mut audio, "different.{other}", "PostMix", "Initialize");
        assert_eq!(apply(&mut device, &mut audio, true), Err(AudioError::VerificationFailed));
        assert!(!device.attached);
        assert_eq!(fs::read(&config).unwrap(), b"before");
        finish_recovery(&seal, Some((ID, existed))).unwrap();
        assert_eq!(existing_backups(&state, ID).unwrap(), [false, false]);
        fs::remove_dir_all(state).unwrap();
    }

    #[test]
    fn cancel_edit_attach_detach_uses_the_new_config() {
        let state = directory("cancel");
        let mut device = Device { state: state.clone(), attached: false };
        let mut audio = Audio(Reload::default());
        for stage in ["PreMix", "PostMix"] { notify(&mut audio, ID, stage, "Initialize"); }
        let config = state.join("config.txt");
        fs::write(&config, b"before").unwrap();
        fs::write(state.join("wizard.original"), b"before").unwrap();
        let existed = existing_backups(&state, ID).unwrap();
        let before = device.snapshot(ID).unwrap();
        apply(&mut device, &mut audio, true).unwrap();
        assert_eq!(existing_backups(&state, ID).unwrap(), [true, true]);
        device.restore(&before).unwrap();
        restore(&state, existed).unwrap();
        assert_eq!(existing_backups(&state, ID).unwrap(), [false, false]);
        fs::write(&config, b"Preamp: -6 dB\r\n").unwrap();
        apply(&mut device, &mut audio, true).unwrap();
        apply(&mut device, &mut audio, false).unwrap();
        assert_eq!(fs::read(&config).unwrap(), b"Preamp: -6 dB\r\n");
        fs::remove_dir_all(state).unwrap();
    }

    #[test]
    fn interrupted_audition_and_failed_publication_restore_before_more_work() {
        let state = directory("audition-interrupted");
        let config = state.join("config.txt");
        let original = state.join("wizard.original");
        let [fx, cfg] = attach_files(&state, ID);
        fs::write(&fx, b"preexisting").unwrap();
        let existed = existing_backups(&state, ID).unwrap();
        for interrupted in [true, false] {
            fs::write(&original, b"original").unwrap();
            fs::write(&cfg, b"new").unwrap();
            fs::write(&config, b"bypass").unwrap();
            if interrupted {
                let start = AudioCommand::Wizard("start".into(), Some(ID.into()));
                assert!(wizard_gate(&start, false, original.exists(), || Err("readback failed".into())).is_err());
                assert!(original.exists());
                wizard_gate(&start, false, original.exists(), || restore(&state, existed)).unwrap();
            } else {
                let failed = finish_wizard_step(&state, Err("save failed".into()), || restore(&state, existed));
                assert_eq!(failed.unwrap_err(), "save failed");
            }
            assert_eq!(fs::read(&config).unwrap(), b"original");
            assert!(!original.exists());
            assert_eq!(fs::read(&fx).unwrap(), b"preexisting");
            assert!(!cfg.exists());
        }
        fs::remove_dir_all(state).unwrap();
    }

    fn rollback_original(state: &Path) -> Result<(), String> {
        let original = state.join("wizard.original");
        let bytes = fs::read(&original).map_err(|e| e.to_string())?;
        fs::write(state.join("config.txt"), &bytes).map_err(|e| e.to_string())?;
        fs::remove_file(&original).map_err(|e| e.to_string())?;
        Ok(())
    }

    #[test]
    fn restore_pre_wizard_guarded_refuses_pending_inner_recovery() {
        let pending = [
            vec!["transaction"],
            vec!["apply.journal"],
            vec!["apply.journal.cfg"],
            vec!["transaction", "apply.journal"],
            vec!["transaction", "apply.journal.cfg"],
            vec!["apply.journal", "apply.journal.cfg"],
            vec!["transaction", "apply.journal", "apply.journal.cfg"],
        ];
        for files in pending {
            let state = directory(&format!("guard-{}", files.join("-")));
            fs::write(state.join("wizard.original"), b"before").unwrap();
            fs::write(state.join("config.txt"), b"changed").unwrap();
            for name in &files {
                fs::write(state.join(name), b"pending").unwrap();
            }
            let mut rolled_back = false;
            let err = restore_pre_wizard_guarded(&state, || {
                rolled_back = true;
                rollback_original(&state)
            })
            .unwrap_err();
            assert_eq!(err, "Inner recovery is pending");
            assert!(!rolled_back);
            assert_eq!(fs::read(state.join("wizard.original")).unwrap(), b"before");
            assert_eq!(fs::read(state.join("config.txt")).unwrap(), b"changed");
            for name in &files {
                assert!(state.join(name).exists());
            }
            let skipped = finish_wizard_step(&state, Err("wizard failed".into()), || {
                rolled_back = true;
                rollback_original(&state)
            });
            assert_eq!(skipped.unwrap_err(), "wizard failed");
            assert!(!rolled_back);
            assert!(state.join("wizard.original").exists());
            fs::remove_dir_all(state).unwrap();
        }
    }

    #[test]
    fn restore_pre_wizard_guarded_restores_once_inner_recovery_is_gone() {
        let state = directory("guard-clear");
        fs::write(state.join("wizard.original"), b"before").unwrap();
        fs::write(state.join("config.txt"), b"changed").unwrap();
        fs::write(state.join("transaction"), b"pending").unwrap();
        fs::write(state.join("apply.journal"), b"pending").unwrap();
        fs::write(state.join("apply.journal.cfg"), b"pending").unwrap();
        assert!(restore_pre_wizard_guarded(&state, || rollback_original(&state)).is_err());
        assert!(state.join("wizard.original").exists());
        fs::remove_file(state.join("transaction")).unwrap();
        fs::remove_file(state.join("apply.journal")).unwrap();
        fs::remove_file(state.join("apply.journal.cfg")).unwrap();
        restore_pre_wizard_guarded(&state, || rollback_original(&state)).unwrap();
        assert_eq!(fs::read(state.join("config.txt")).unwrap(), b"before");
        assert!(!state.join("wizard.original").exists());
        fs::remove_dir_all(state).unwrap();
    }

    #[test]
    fn reopened_session_blocks_conflicting_clients_until_finished() {
        let data = [&[1u8][..], ID.as_bytes()].concat();
        let session = wizard_session(&data).unwrap();
        assert_eq!(session.device_id, ID);
        assert_eq!(session.mode_index, 1);
        assert_eq!(session.phase.as_str(), "eq");
        for command in [
            AudioCommand::Write(EqConfig::flat_15()), AudioCommand::Restore,
            AudioCommand::Apply(ID.into(), ApoMode::SfxEfx, Default::default(), true),
            AudioCommand::Wizard("start".into(), Some(ID.into())),
        ] {
            assert!(wizard_gate(&command, true, true, || unreachable!()).is_err());
            assert!(wizard_gate(&command, false, false, || unreachable!()).is_ok());
        }
        for action in ["confirm_heard", "report_not_heard", "cancel"] {
            let command = AudioCommand::Wizard(action.into(), None);
            assert!(wizard_gate(&command, true, true, || unreachable!()).is_ok());
        }
    }

    #[test]
    fn cleanup_is_restartable_after_each_removal_and_keeps_seal_on_failure() {
        let state = directory("cleanup");
        let files = ["apply.journal", "apply.journal.cfg", "transaction"].map(|p| state.join(p));
        for interrupted in 0..3 {
            for file in &files[interrupted..] { fs::write(file, b"record").unwrap(); }
            if interrupted < 2 {
                let blocked = &files[interrupted];
                fs::remove_file(blocked).unwrap();
                fs::create_dir(blocked).unwrap();
                assert!(finish_recovery(&files[2], None).is_err());
                assert!(files[2].exists());
                fs::remove_dir(blocked).unwrap();
            }
            finish_recovery(&files[2], None).unwrap();
            assert!(files.iter().all(|p| !p.exists()));
        }
        fs::remove_dir(state).unwrap();
    }
}
