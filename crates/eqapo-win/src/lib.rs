//! Typed native IPC shared by the installed host and its UAC boundary.
use eqapo_core::{
    json::{ self, Json },
    sim::{ eq_from_json, flags_from_json },
    ApoMode,
    EqConfig,
    TroubleshootingFlags,
    SimEngine,
};
pub mod installer;
/// Win32 `PIPE_ACCESS_INBOUND`: the named-pipe server reads, the client writes.
pub const PIPE_ACCESS_INBOUND: u32 = 0x0000_0001;
/// Win32 `FILE_FLAG_FIRST_PIPE_INSTANCE`: fail if the pipe name already exists.
pub const FILE_FLAG_FIRST_PIPE_INSTANCE: u32 = 0x0008_0000;
/// `CreateNamedPipeW` `dwOpenMode` for Equalizer APO's DeviceTestPipeName probe.
pub const TEST_PIPE_OPEN_MODE: u32 = PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE;
#[cfg(windows)]
pub mod registry_win;
#[cfg(windows)]
pub mod scm_win;
#[cfg(windows)]
pub mod wasapi_win;

use std::{fs, path::Path};

fn reparse(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    metadata.is_symlink()
}

pub fn check_path(path: &Path) -> Result<(), String> {
    if !path.is_absolute() ||
        path.components().any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err("Unsafe path".into());
    }
    // A trailing separator can make metadata lookup follow the final link.
    let normalized: std::path::PathBuf = path.components().collect();
    for p in normalized.ancestors() {
        match fs::symlink_metadata(p) {
            Ok(m) if reparse(&m) => {
                return Err("Reparse point refused".into());
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(e.to_string());
            }
            _ => {}
        }
    }
    Ok(())
}

/// Verify the registered installation before skipping or completing silent setup.
pub fn lookup_apo(
    root: &Path,
    get: impl Fn(&str) -> Result<Option<String>, String>,
    check: impl Fn(&Path) -> Result<(), String>,
    probe: impl FnOnce(&Path) -> std::io::Result<fs::Metadata>,
) -> Result<bool, String> {
    for name in ["InstallPath", "", "ConfigPath"] {
        let Some(value) = get(name)? else { continue };
        if value.trim().is_empty() { continue; }
        let path = Path::new(&value);
        let relative = path.strip_prefix(root).map_err(|_| "Outside Program Files")?;
        if relative.to_string_lossy().contains(':') ||
            relative.components().any(|c| c == std::path::Component::ParentDir)
        {
            return Err("Unsafe APO path".into());
        }
        let dir = if name == "ConfigPath" {
            check(path)?;
            path.parent().ok_or("Invalid ConfigPath")?
        } else {
            path
        };
        if !dir.starts_with(root) { return Err("Outside Program Files".into()); }
        let dll = dir.join("EqualizerAPO.dll");
        check(&dll)?;
        return match probe(&dll) {
            Ok(m) if reparse(&m) => Err("Reparse point refused".into()),
            Ok(m) => Ok(m.is_file()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.to_string()),
        };
    }
    Ok(false)
}

pub const FLAGS: [&str; 5] = [
    "install_pre_mix",
    "use_original_pre_mix",
    "install_post_mix",
    "use_original_post_mix",
    "allow_silent_buffer_modification",
];
pub enum Request {
    Health,
    Read,
    Write(EqConfig),
    Devices,
    Apply(String, ApoMode, TroubleshootingFlags, bool),
    WizardStatus,
    Wizard(String, Option<String>),
    TrayStatus,
    Tray(Option<bool>, Option<bool>),
    Exit,
}

pub fn object<const N: usize>(items: [(&str, Json); N]) -> Json {
    Json::Obj(
        items.into_iter()
            .map(|(k, v)| (k.into(), v))
            .collect()
    )
}

/// Preserve the JSON type of a Tauri argument, including explicit null.
pub fn ipc_input(method: &str, path: &str, encoded: Option<String>) -> String {
    match encoded {
        Some(value) => value,
        None if method == "GET" || matches!((method, path),
            ("POST", "/api/tray/exit" | "/api/installer/start" |
                "/api/installer/reset" | "/api/installer/launch")) => "{}".into(),
        None => "null".into(),
    }
}

/// Rust's float parser also accepts leading zeroes and empty fractions.
/// Check those JSON constraints outside strings before the core converts numbers.
fn check_numbers(input: &str) -> Result<(), String> {
    let mut bytes = input.bytes().peekable();
    while let Some(b) = bytes.next() {
        match b {
            b'"' => while let Some(c) = bytes.next() {
                match c {
                    b'\\' => { bytes.next(); }
                    b'"' => break,
                    _ => {}
                }
            },
            b'-' | b'0'..=b'9' => {
                let first = if b == b'-' { bytes.next().ok_or("Missing digits")? } else { b };
                if !first.is_ascii_digit() ||
                    (first == b'0' && bytes.peek().is_some_and(u8::is_ascii_digit)) {
                    return Err("Invalid JSON number".into());
                }
                while bytes.next_if(u8::is_ascii_digit).is_some() {}
                if bytes.next_if_eq(&b'.').is_some() {
                    bytes.next_if(u8::is_ascii_digit).ok_or("Missing fractional digits")?;
                    while bytes.next_if(u8::is_ascii_digit).is_some() {}
                }
                if bytes.next_if(|c| matches!(c, b'e' | b'E')).is_some() {
                    bytes.next_if(|c| matches!(c, b'+' | b'-'));
                    bytes.next_if(u8::is_ascii_digit).ok_or("Missing exponent digits")?;
                    while bytes.next_if(u8::is_ascii_digit).is_some() {}
                }
            }
            _ => {}
        }
    }
    Ok(())
}

pub fn body(input: &str) -> Result<Json, String> {
    if input.len() > 65536 {
        return Err("Body exceeds 64 KiB".into());
    }
    check_numbers(input)?;
    let v = json::parse(input)?;
    v.as_obj().ok_or("Expected a JSON object")?;
    Ok(v)
}

fn fields(v: &Json, allowed: &[&str]) -> Result<(), String> {
    if v.as_obj()
            .ok_or("Expected object")?
            .keys()
            .any(|k| !allowed.contains(&k.as_str()))
    {
        return Err("Unexpected field".into());
    }
    Ok(())
}

fn endpoint(v: &Json) -> Result<String, String> {
    let id = v.as_str().ok_or("Expected device ID")?;
    if id.is_empty() ||
        id.len() > 256 ||
        !id.bytes().all(|b| b.is_ascii_alphanumeric() || b"{}.-_".contains(&b)) ||
        id.contains("..")
    {
        return Err("Invalid device ID".into());
    }
    Ok(id.into())
}

pub fn parse_request(method: &str, path: &str, input: &str) -> Result<Request, String> {
    use Request::*;
    let v = body(input)?;
    let boolean = |k: &str|
        v.get(k)
            .map(|b| b.as_bool().ok_or("Expected boolean"))
            .transpose();
    let id = || v.get("device_id").map(endpoint).transpose();
    match (method, path) {
        ("GET", "/api/health") => Ok(Health),
        ("GET", "/api/eq") => {
            fields(&v, &[])?;
            Ok(Read)
        }
        ("PUT", "/api/eq") => {
            fields(&v, &["enabled", "preamp", "mode", "bands", "preset_name"])?;
            if let Some(bands) = v.get("bands").and_then(Json::as_arr) {
                for b in bands {
                    fields(b, &["freq", "gain", "q"])?;
                    if b.get("q").is_some_and(|q| q.as_f64().is_none()) {
                        return Err("Invalid Q".into());
                    }
                }
            }
            Ok(Write(eq_from_json(&v)?))
        }
        ("GET", "/api/devices") => Ok(Devices),
        ("POST", "/api/apply") => {
            fields(&v, &["device_id", "mode", "flags", "attach"])?;
            if let Some(f) = v.get("flags") {
                fields(f, &FLAGS)?;
            }
            let mode = v
                .get("mode")
                .map(|m| m.as_str().and_then(ApoMode::parse).ok_or("Unknown mode"))
                .transpose()?
                .unwrap_or(ApoMode::LfxGfx);
            Ok(
                Apply(
                    id()?.ok_or("Missing endpoint")?,
                    mode,
                    flags_from_json(v.get("flags"))?,
                    boolean("attach")?.unwrap_or(true)
                )
            )
        }
        ("GET", "/api/wizard") => Ok(WizardStatus),
        ("POST", "/api/wizard") => {
            fields(&v, &["action", "device_id"])?;
            let action = v.get("action").and_then(Json::as_str).ok_or("Missing action")?;
            let device = id()?;
            match action {
                "start" if device.is_some() => {}
                "confirm_heard" | "report_not_heard" | "cancel" => {}
                _ => {
                    return Err("Invalid wizard request".into());
                }
            }
            Ok(Wizard(action.into(), device))
        }
        ("GET", "/api/tray") => Ok(TrayStatus),
        ("PUT", "/api/tray") => {
            fields(&v, &["bypass", "launch_at_startup", "path"])?;
            Ok(Tray(boolean("bypass")?, boolean("launch_at_startup")?))
        }
        ("POST", "/api/tray/exit") => Ok(Exit),
        _ => Err("Unknown native operation".into()),
    }
}

/// Convert the current EQ response into a tray write without read-only fields.
pub fn tray_write_payload(mut eq: Json, bypass: bool) -> Result<String, String> {
    let fields = eq.as_obj_mut().ok_or("Invalid EQ")?;
    fields.remove("curve");
    fields.remove("write_ms");
    fields.insert("enabled".into(), json::b(!bypass));
    Ok(eq.stringify())
}

pub fn dispatch(
    method: &str,
    path: &str,
    input: &str,
    run: impl FnOnce(Request) -> Result<Json, String>
) -> (u16, Json) {
    let error = |e| object([("error", Json::Str(e))]);
    match parse_request(method, path, input) {
        Err(e) => (400, error(e)),
        Ok(r) =>
            match run(r) {
                Ok(v) => (200, v),
                Err(e) => (409, error(e)),
            }
    }
}

pub fn simulate(engine: &SimEngine, r: Request) -> Result<Json, String> {
    use Request::*;
    (
        match r {
            Health => Ok(engine.health()),
            Read => Ok(engine.get_eq()),
            Write(cfg) => engine.put_eq(cfg),
            Devices => Ok(engine.devices()),
            Apply(id, m, f, a) => engine.apply(&id, m, f, a),
            WizardStatus => Ok(engine.snapshot().get("wizard").cloned().unwrap_or(Json::Null)),
            Wizard(a, id) => engine.wizard_action(&a, id.as_deref()),
            TrayStatus => Ok(engine.get_tray()),
            Tray(b, l) => engine.put_tray(b, l),
            Exit => Ok(engine.exit_tray()),
        }
    ).map_err(|e| e.message())
}

/// Only the helper accepts recovery. A caller can never nominate a file.
pub enum AudioCommand {
    Read,
    Write(EqConfig),
    Restore,
    Apply(String, ApoMode, TroubleshootingFlags, bool),
    Wizard(String, Option<String>),
}

impl AudioCommand {
    /// Check the requested endpoint on both sides of UAC. A running wizard
    /// handles removal itself so it can restore its pre-wizard snapshot.
    pub fn check_endpoint(&self, present: impl FnOnce(&str) -> bool) -> Result<(), String> {
        let id = match self {
            Self::Apply(id, ..) => id,
            Self::Wizard(action, Some(id)) if action == "start" => id,
            _ => return Ok(()),
        };
        if !present(id) {
            return Err("endpoint_removed".into());
        }
        Ok(())
    }
}

pub fn audio_command(op: &str, input: &str) -> Result<AudioCommand, String> {
    let (method, path) = match op {
        "read" => ("GET", "/api/eq"),
        "write" => ("PUT", "/api/eq"),
        "restore" => {
            fields(&body(input)?, &[])?;
            return Ok(AudioCommand::Restore);
        }
        "apply" => ("POST", "/api/apply"),
        "wizard" => ("POST", "/api/wizard"),
        _ => {
            return Err("Forbidden operation".into());
        }
    };
    match parse_request(method, path, input)? {
        Request::Read => Ok(AudioCommand::Read),
        Request::Write(c) => Ok(AudioCommand::Write(c)),
        Request::Apply(id, m, f, a) => Ok(AudioCommand::Apply(id, m, f, a)),
        Request::Wizard(a, id) => Ok(AudioCommand::Wizard(a, id)),
        _ => Err("Forbidden operation".into()),
    }
}
#[cfg(windows)]
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
#[cfg(windows)]
pub fn last() -> String {
    std::io::Error::last_os_error().to_string()
}

/// Only SYSTEM and Administrators may control or write recovery storage.
/// SDDL comes from ConvertSecurityDescriptorToStringSecurityDescriptorW.
pub fn admin_acl(sddl: &str) -> bool {
    let Some((owner, dacl)) = sddl.split_once("D:") else {
        return false;
    };
    if !matches!(owner, "O:BA" | "O:SY") {
        return false;
    }
    let Some(first) = dacl.find('(') else {
        return false;
    };
    dacl[first..].split_inclusive(')').all(|ace| {
        let Some(body) = ace.strip_prefix('(').and_then(|s| s.strip_suffix(')')) else {
            return false;
        };
        let fields: Vec<_> = body.split(';').collect();
        matches!(fields.as_slice(), ["A", _, "FA", "", "", "BA" | "SY"])
    })
}

pub fn trusted_record<'a>(
    acl: &str,
    reparse: bool,
    record: &'a [u8],
    hash: impl FnOnce(&[u8]) -> Result<installer::Digest, String>
) -> Result<&'a [u8], String> {
    if reparse || !admin_acl(acl) || record.len() < 32 {
        return Err("Untrusted recovery storage".into());
    }
    let (digest, data) = record.split_at(32);
    if digest != hash(data)? {
        return Err("Recovery data changed".into());
    }
    Ok(data)
}

pub fn hook_values(
    original: &eqapo_core::FxPropertiesSnapshot,
    mode: ApoMode,
    flags: &TroubleshootingFlags
) -> std::collections::BTreeMap<String, Option<String>> {
    use eqapo_core::registry::*;
    let mut values = original.values.clone();
    let (pre, post) = match mode {
        ApoMode::LfxGfx => (LFX, GFX),
        ApoMode::SfxMfx => (SFX, MFX),
        ApoMode::SfxEfx => (SFX, EFX),
    };
    for (slot, child, install, keep) in [
        (pre, CHILD_LFX, flags.install_pre_mix, flags.use_original_pre_mix),
        (post, CHILD_GFX, flags.install_post_mix, flags.use_original_post_mix),
    ] {
        if install {
            let previous = if keep { values.get(slot).cloned().flatten() } else { None };
            values.insert(child.into(), previous);
        }
    }
    apply_mode_values(&mut values, mode, flags);
    values.insert(
        "AllowSilentBufferModification".into(),
        Some((flags.allow_silent_buffer_modification as u8).to_string())
    );
    values
}

/// Run one A/B sample without letting a bypass or playback failure replace the user's EQ.
pub fn audition(
    config: &std::path::Path,
    state: &std::path::Path,
    enabled: bool,
    play: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let original = std::fs::read(config).map_err(|e| e.to_string())?;
    let mut test = EqConfig::flat_15();
    test.enabled = enabled;
    test.preamp = -12.0;
    eqapo_core::atomic_write_config(config, &test, state).map_err(|e| e.to_string())?;
    let result = play();
    eqapo_core::config::restore_config_bytes(config, &original).map_err(|e| e.to_string())?;
    result
}

/// Unlike journals, installed files may be readable and executable by ordinary users.
pub fn protected_install_acl(sddl: &str) -> bool {
    const INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
    let Some((owner, acl)) = sddl.split_once("D:") else { return false };
    if !matches!(owner.strip_prefix("O:"), Some("SY" | "BA" | INSTALLER)) {
        return false;
    }
    let Some(start) = acl.find('(') else { return false };
    acl[start..].split_inclusive(')').all(|ace| {
        let Some(ace) = ace.strip_prefix('(').and_then(|s| s.strip_suffix(')')) else {
            return false;
        };
        let fields: Vec<_> = ace.split(';').collect();
        match fields.as_slice() {
            ["D", ..] | ["A", _, _, "", "", "SY" | "BA" | INSTALLER] => true,
            ["A", flags, _, "", "", "CO"] if flags.contains("IO") => true,
            ["A", _, "FR" | "FX" | "FRFX" | "GR" | "GRGX" | "0x1200a9", "", "", _] => true,
            _ => false,
        }
    })
}

/// Compare every field of the core working journal with the sealed transaction.
pub fn journal_matches(s: &eqapo_core::FxPropertiesSnapshot, cfg: &[u8], expect: bool, raw: &[u8]) -> bool {
    let f = &s.flags;
    let mut text = format!(
        "device={}\nowner={}\nacl={}\nattached={}\nmode={}\nexpect={expect}\nflags={}{}{}{}{}\n",
        s.device_id,
        s.owner,
        s.acl,
        s.attached,
        s.mode.as_str(),
        f.install_pre_mix as u8,
        f.use_original_pre_mix as u8,
        f.install_post_mix as u8,
        f.use_original_post_mix as u8,
        f.allow_silent_buffer_modification as u8
    );
    for (k, v) in &s.values {
        text.push_str(&format!("val {k}={}\n", v.as_deref().unwrap_or("<absent>")));
    }
    text.push_str(&format!("config<<\n{}\n>>\n", String::from_utf8_lossy(cfg)));
    text.as_bytes() == raw
}

/// Missing FxProperties means an unconfigured endpoint. Access and enumeration
/// errors must reach the IPC response instead of producing a partial device list.
pub fn collect_devices(
    endpoints: Result<Vec<(String, eqapo_core::DeviceFlow, bool)>, String>,
    inspect: impl Fn(&str) -> Result<(Option<String>, Option<eqapo_core::FxPropertiesSnapshot>), String>,
) -> Result<Vec<eqapo_core::registry::AudioDevice>, String> {
    endpoints?.into_iter().map(|(id, flow, is_default)| {
        let (name, snapshot) = inspect(&id).map_err(|e| format!("{id}: {e}"))?;
        let (attached, mode, flags) = snapshot
            .map(|s| (s.attached, s.mode, s.flags))
            .unwrap_or((false, ApoMode::LfxGfx, TroubleshootingFlags::default()));
        Ok(eqapo_core::registry::AudioDevice {
            name: name.unwrap_or_else(|| id.clone()), id, flow, is_default, attached, mode, flags,
        })
    }).collect()
}

/// The core stores a sanitized pre-attach config name alongside the native snapshot.
pub fn attach_files(state: &std::path::Path, id: &str) -> [std::path::PathBuf; 2] {
    let safe: String = id.chars().map(|c| {
        if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }
    }).collect();
    [state.join(format!("{id}.original")), state.join(format!("pre-attach-{safe}.cfg"))]
}

pub fn existing_backups(state: &std::path::Path, id: &str) -> std::io::Result<[bool; 2]> {
    let [fx, config] = attach_files(state, id);
    Ok([fx.try_exists()?, config.try_exists()?])
}

/// Only call after readback verifies rollback. Remove the seal last so every
/// interrupted prefix of cleanup can be retried from the same trusted record.
pub fn finish_recovery(
    seal: &std::path::Path,
    backups: Option<(&str, [bool; 2])>,
) -> std::io::Result<()> {
    use std::fs::remove_file;
    let state = seal.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    let remove = |path| match remove_file(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    };
    if let Some((id, existed)) = backups {
        if endpoint(&json::s(id)).is_err() {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        for (path, keep) in attach_files(state, id).into_iter().zip(existed) {
            if !keep { remove(path)?; }
        }
    }
    if seal.ends_with("transaction") {
        remove(state.join("apply.journal"))?;
        remove(state.join("apply.journal.cfg"))?;
    }
    remove_file(seal)
}

/// An original without a published session means an audition never committed.
pub fn wizard_gate(
    command: &AudioCommand,
    active: bool,
    original: bool,
    recover: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    if active {
        if !original { return Err("Wizard snapshot missing".into()); }
        match command {
            AudioCommand::Read => Ok(()),
            AudioCommand::Wizard(action, _) if action != "start" => Ok(()),
            _ => Err("Finish or cancel the active wizard first".into()),
        }
    } else if original {
        recover()
    } else {
        Ok(())
    }
}

/// True when an inner apply still has recovery files that must replay first.
pub fn pending_inner_recovery(state: &std::path::Path) -> Result<bool, String> {
    for name in ["transaction", "apply.journal", "apply.journal.cfg"] {
        if state.join(name).try_exists().map_err(|e| e.to_string())? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Roll back `wizard.original` only after inner transaction recovery is gone.
pub fn restore_pre_wizard_guarded(
    state: &std::path::Path,
    rollback: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    if pending_inner_recovery(state)? {
        return Err("Inner recovery is pending".into());
    }
    rollback()
}

/// Publication is part of the wizard step. If an inner transaction still
/// needs recovery it must be replayed before the outer wizard snapshot.
pub fn finish_wizard_step(
    state: &std::path::Path,
    result: Result<i32, String>,
    restore: impl FnOnce() -> Result<(), String>,
) -> Result<i32, String> {
    if result.is_err() &&
        state.join("wizard.original").try_exists().map_err(|e| e.to_string())? &&
        !pending_inner_recovery(state)? {
        restore()?;
    }
    result
}

/// Only the pinned ID and mode are public. The rollback data remains admin-only.
pub fn wizard_session(bytes: &[u8]) -> Result<eqapo_core::wizard::WizardSession, String> {
    let (&index, raw) = bytes.split_first().ok_or("Invalid wizard session")?;
    let id = std::str::from_utf8(raw).map_err(|_| "Invalid wizard endpoint")?;
    if index as usize >= ApoMode::wizard_order().len() {
        return Err("Invalid wizard mode".into());
    }
    Ok(eqapo_core::wizard::WizardSession {
        device_id: endpoint(&json::s(id))?,
        mode_index: index as usize,
        phase: eqapo_core::wizard::WizardPhase::Eq,
        error: None,
        restore_pending: false,
    })
}

/// Equalizer APO sends an Initialize event for each loaded mix stage.
/// Only events for this exact endpoint in the current restart count.
#[derive(Default)]
pub struct Reload {
    pre: bool,
    post: bool,
}

impl Reload {
    pub fn observe(&mut self, id: &str, message: &str) {
        let Ok(event) = json::parse(message) else { return };
        let field = |key| event.get(key).and_then(Json::as_str);
        let Some((_, guid)) = id.rsplit_once('.') else { return };
        if field("phase") != Some("Initialize") ||
            !field("deviceGuid").is_some_and(|value| value.eq_ignore_ascii_case(guid)) {
            return;
        }
        match field("stage") {
            Some("PreMix") => self.pre = true,
            Some("PostMix") => self.post = true,
            _ => {}
        }
    }

    pub fn loaded(&self, flags: &TroubleshootingFlags) -> bool {
        (flags.install_pre_mix || flags.install_post_mix) &&
            (!flags.install_pre_mix || self.pre) && (!flags.install_post_mix || self.post)
    }
}
