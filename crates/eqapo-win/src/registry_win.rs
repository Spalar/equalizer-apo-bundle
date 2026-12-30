//! Fixed registry roots and admin-owned recovery records for the native backend.
pub use crate::{
    FILE_FLAG_FIRST_PIPE_INSTANCE,
    PIPE_ACCESS_INBOUND,
    TEST_PIPE_OPEN_MODE,
};
use crate::{
    admin_acl,
    hook_values,
    installer::{ self, sha256 },
    last,
    object,
    scm_win::Services,
    trusted_record,
    wasapi_win,
    wide,
    AudioCommand,
    FLAGS,
};
use eqapo_core::{
    audio_service::AudioHost,
    config::restore_config_bytes,
    json::{ self, Json },
    registry::*,
    wizard::{ WizardHost, WizardSession, WizardPhase },
    AudioError,
    AutoWizard,
    EqConfig,
    parse_config,
};
use std::{
    fs,
    path::{ Path, PathBuf },
    ptr::{ null, null_mut },
    os::windows::fs::{ MetadataExt, OpenOptionsExt },
    collections::BTreeMap,
};

const MACHINE: usize = 0x80000002u32 as i32 as usize;
const USER: usize = 0x80000001u32 as i32 as usize;
const APO: &str = r"SOFTWARE\EqualizerAPO";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NAMES: [&str; 8] = [
    LFX,
    GFX,
    SFX,
    MFX,
    EFX,
    CHILD_LFX,
    CHILD_GFX,
    "AllowSilentBufferModification",
];
#[repr(C)]
struct Security {
    size: u32,
    descriptor: usize,
    inherit: i32,
}
#[link(name = "advapi32")]
extern "system" {
    fn OpenProcessToken(process: usize, access: u32, token: *mut usize) -> i32;
    fn SetTokenInformation(token: usize, class: u32, data: *const usize, size: u32) -> i32;
    fn CreateWellKnownSid(kind: u32, domain: usize, sid: *mut u32, size: *mut u32) -> i32;
    fn RegCreateKeyExW(root: usize, path: *const u16, reserved: u32, class: usize, options: u32,
        access: u32, security: usize, out: *mut usize, disposition: *mut u32) -> i32;
    fn RegOpenKeyExW(
        root: usize,
        path: *const u16,
        options: u32,
        access: u32,
        out: *mut usize
    ) -> i32;
    fn RegGetValueW(
        key: usize,
        path: *const u16,
        name: *const u16,
        flags: u32,
        kind: *mut u32,
        data: *mut u8,
        len: *mut u32
    ) -> i32;
    fn RegSetValueExW(
        key: usize,
        name: *const u16,
        reserved: u32,
        kind: u32,
        data: *const u8,
        len: u32
    ) -> i32;
    fn RegDeleteValueW(key: usize, name: *const u16) -> i32;
    fn RegCloseKey(key: usize) -> i32;
    fn GetNamedSecurityInfoW(
        name: *const u16,
        kind: u32,
        info: u32,
        owner: *mut usize,
        group: *mut usize,
        dacl: *mut usize,
        sacl: *mut usize,
        sd: *mut usize
    ) -> u32;
    fn ConvertSecurityDescriptorToStringSecurityDescriptorW(
        sd: usize,
        version: u32,
        info: u32,
        s: *mut *mut u16,
        len: *mut u32
    ) -> i32;
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        s: *const u16,
        version: u32,
        sd: *mut usize,
        len: *mut u32
    ) -> i32;
}
#[link(name = "kernel32")]
extern "system" {
    fn CloseHandle(handle: usize) -> i32;
    fn LocalFree(ptr: usize) -> usize;
    fn CreateDirectoryW(path: *const u16, security: *const Security) -> i32;
}
#[link(name = "shell32")]
extern "system" {
    fn SHGetFolderPathW(window: usize, id: i32, token: usize, flags: u32, out: *mut u16) -> i32;
}

fn folder(id: i32) -> Result<PathBuf, String> {
    let mut buf = [0; 260];
    if (unsafe { SHGetFolderPathW(0, id, 0, 0, buf.as_mut_ptr()) }) != 0 {
        return Err("Windows folder unavailable".into());
    }
    Ok(
        PathBuf::from(
            String::from_utf16(
                &buf
                    [
                        ..buf
                            .iter()
                            .position(|&b| b == 0)
                            .ok_or("Invalid folder")?
                    ]
            ).map_err(|e| e.to_string())?
        )
    )
}

pub fn program_files() -> Result<PathBuf, String> {
    folder(0x26)
}

fn win(code: i32) -> Result<(), String> {
    if code == 0 { Ok(()) } else { Err(std::io::Error::from_raw_os_error(code).to_string()) }
}
struct Key(usize);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            RegCloseKey(self.0);
        }
    }
}

impl Key {
    fn open(root: usize, path: &str, write: bool) -> Result<Option<Self>, String> {
        let mut k = 0;
        let code = unsafe {
            RegOpenKeyExW(root, wide(path).as_ptr(), 0, if write { 3 } else { 1 }, &mut k)
        };
        if code == 2 {
            return Ok(None);
        }
        win(code)?;
        Ok(Some(Self(k)))
    }

    fn get(&self, name: &str) -> Result<Option<String>, String> {
        let mut buf = [0u16; 32768];
        let mut len = 65536;
        let status = unsafe {
            RegGetValueW(
                self.0,
                null(),
                wide(name).as_ptr(),
                2,
                null_mut(),
                buf.as_mut_ptr().cast(),
                &mut len
            )
        };
        if status == 2 {
            return Ok(None);
        }
        win(status)?;
        let value = String::from_utf16(&buf[..(len as usize) / 2]).map_err(|e| e.to_string())?;
        let s = value.trim_end_matches('\0');
        if s.contains(['\0', '\r', '\n']) || s == "<absent>" {
            return Err("Invalid registry string".into());
        }
        Ok(Some(s.into()))
    }

    fn set(&self, name: &str, value: Option<&str>) -> Result<(), String> {
        let name = wide(name);
        unsafe {
            if let Some(s) = value {
                let data = wide(s);
                win(
                    RegSetValueExW(
                        self.0,
                        name.as_ptr(),
                        0,
                        1,
                        data.as_ptr().cast(),
                        (2 * data.len()) as u32
                    )
                )
            } else {
                match RegDeleteValueW(self.0, name.as_ptr()) {
                    2 => Ok(()),
                    code => win(code),
                }
            }
        }
    }
}

pub fn apo_present() -> Result<bool, String> {
    Ok(Key::open(MACHINE, APO, false)?.is_some())
}

pub fn startup(change: Option<bool>) -> Result<bool, String> {
    let k = match Key::open(USER, RUN, change.is_some())? {
        Some(k) => k,
        None if change == Some(true) => {
            let mut handle = 0;
            win(unsafe { RegCreateKeyExW(USER, wide(RUN).as_ptr(), 0, 0, 0, 3, 0, &mut handle, null_mut()) })?;
            Key(handle)
        }
        None => return Ok(false),
    };
    let app = installer::installed()?.join(installer::FILES[1]);
    let quoted = format!("\"{}\"", app.display());
    if let Some(on) = change {
        if on {
            let _guard = installer::lock(&app)?;
            k.set("EqApoModern", Some(&quoted))?;
        } else if k.get("EqApoModern")?.as_ref() == Some(&quoted) {
            k.set("EqApoModern", None)?;
        }
    }
    Ok(k.get("EqApoModern")?.as_ref() == Some(&quoted))
}

fn io(e: std::io::Error) -> String {
    e.to_string()
}

pub fn check_path(path: &Path) -> Result<(), String> {
    if !path.is_absolute() ||
        path.components().any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err("Unsafe path".into());
    }
    for p in path.ancestors() {
        match fs::symlink_metadata(p) {
            Ok(m) if (m.file_attributes() & 0x400) != 0 => {
                return Err("Reparse point refused".into());
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(io(e));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Require each existing ancestor below Program Files to be protected from swaps.
pub(crate) fn protected_install(path: &Path) -> Result<(), String> {
    let root = program_files()?;
    check_path(path)?;
    if !path.starts_with(&root) { return Err("Outside Program Files".into()); }
    for p in path.ancestors().take_while(|p| *p != root) {
        if p.try_exists().map_err(io)? &&
            !crate::protected_install_acl(&security(p.to_str().ok_or("Invalid path")?, 1)?) {
            return Err("Installation path is not administrator-controlled".into());
        }
    }
    Ok(())
}

pub fn config_path() -> Result<PathBuf, String> {
    let k = Key::open(MACHINE, APO, false)?.ok_or("Equalizer APO is not installed")?;
    let dir = match k.get("ConfigPath")? {
        Some(s) => PathBuf::from(s),
        None =>
            PathBuf::from(
                k.get("InstallPath")?.or(k.get("")?).ok_or("Missing APO install path")?
            ).join("config"),
    };
    if !dir.starts_with(program_files()?) ||
        dir.to_string_lossy()
            .chars()
            .skip(2)
            .any(|c| c == ':')
    {
        return Err("Untrusted APO directory".into());
    }
    let path = dir.join("config.txt");
    protected_install(&path)?;
    let tmp = dir.join("config.txt.tmp");
    check_path(&tmp)?;
    if tmp.try_exists().map_err(io)? {
        validate(&tmp)?;
    }
    Ok(path)
}

fn security(name: &str, kind: u32) -> Result<String, String> {
    unsafe {
        let mut sd = 0;
        let mut owner = 0;
        let mut dacl = 0;
        win(
            GetNamedSecurityInfoW(
                wide(name).as_ptr(),
                kind,
                5,
                &mut owner,
                null_mut(),
                &mut dacl,
                null_mut(),
                &mut sd
            ) as i32
        )?;
        let mut s = null_mut();
        let mut len = 0;
        let ok = ConvertSecurityDescriptorToStringSecurityDescriptorW(sd, 1, 5, &mut s, &mut len);
        LocalFree(sd);
        if ok == 0 {
            return Err(last());
        }
        let result = String::from_utf16(std::slice::from_raw_parts(s, len as usize)).map_err(|e|
            e.to_string()
        );
        LocalFree(s as usize);
        Ok(result?.trim_end_matches('\0').into())
    }
}

fn validate(path: &Path) -> Result<String, String> {
    check_path(path)?;
    let acl = security(path.to_str().ok_or("Invalid state path")?, 1)?;
    if !admin_acl(&acl) {
        return Err("Admin-only recovery storage required".into());
    }
    Ok(acl)
}

fn state() -> Result<PathBuf, String> {
    let mut path = folder(0x23)?;
    for component in ["EqApoModern", "state"] {
        path.push(component);
        check_path(&path)?;
        if !path.try_exists().map_err(io)? {
            unsafe {
                let mut sa = Security {
                    size: std::mem::size_of::<Security>() as u32,
                    descriptor: 0,
                    inherit: 0,
                };
                if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                        wide("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)").as_ptr(),
                        1,
                        &mut sa.descriptor,
                        null_mut()
                    ) == 0
                {
                    return Err(last());
                }
                let created = CreateDirectoryW(
                    wide(path.to_str().ok_or("Invalid state path")?).as_ptr(),
                    &sa
                );
                LocalFree(sa.descriptor);
                if created == 0 {
                    return Err(last());
                }
            }
        }
        validate(&path)?;
    }
    for entry in fs::read_dir(&path).map_err(io)? {
        validate(&entry.map_err(io)?.path())?;
    }
    Ok(path)
}

fn save(path: &Path, data: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let tmp = path.with_extension("pending");
    let mut f = fs::File::create(&tmp).map_err(io)?;
    f.write_all(&sha256(data)?)
        .and_then(|_| f.write_all(data))
        .and_then(|_| f.sync_all())
        .map_err(io)?;
    drop(f);
    fs::rename(tmp, path).map_err(io)
}

fn load(path: &Path) -> Result<Vec<u8>, String> {
    let acl = validate(path)?;
    let bytes = fs::read(path).map_err(io)?;
    Ok(trusted_record(&acl, false, &bytes, sha256)?.to_vec())
}

fn endpoint_key(id: &str) -> Result<String, String> {
    let (flow, guid) = if let Some(g) = id.strip_prefix("{0.0.0.00000000}.") {
        ("Render", g)
    } else if let Some(g) = id.strip_prefix("{0.0.1.00000000}.") {
        ("Capture", g)
    } else {
        return Err("Invalid MMDevice ID".into());
    };
    if guid.len() != 38 ||
        !guid.starts_with('{') ||
        !guid.ends_with('}') ||
        !guid[1..37]
            .bytes()
            .enumerate()
            .all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            })
    {
        return Err("Invalid endpoint GUID".into());
    }
    Ok(format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\{flow}\{guid}"))
}

fn flags_json(f: &TroubleshootingFlags) -> Json {
    Json::Obj(
        FLAGS.into_iter()
            .zip([
                f.install_pre_mix,
                f.use_original_pre_mix,
                f.install_post_mix,
                f.use_original_post_mix,
                f.allow_silent_buffer_modification,
            ])
            .map(|(k, v)| (k.into(), json::b(v)))
            .collect()
    )
}

fn encode(s: &FxPropertiesSnapshot) -> Json {
    object([
        ("id", json::s(&s.device_id)),
        ("owner", json::s(&s.owner)),
        ("acl", json::s(&s.acl)),
        ("mode", json::s(s.mode.as_str())),
        ("attached", json::b(s.attached)),
        ("flags", flags_json(&s.flags)),
        (
            "values",
            Json::Obj(
                s.values
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone().map(Json::Str).unwrap_or(Json::Null)))
                    .collect()
            ),
        ),
    ])
}

fn decode(bytes: &[u8]) -> Result<FxPropertiesSnapshot, String> {
    let v = json::parse(std::str::from_utf8(bytes).map_err(|_| "Invalid snapshot")?)?;
    let string = |k| v.get(k).and_then(Json::as_str).ok_or("Invalid snapshot");
    let id = string("id")?;
    endpoint_key(id)?;
    let mut values = BTreeMap::new();
    let raw = v.get("values").ok_or("Missing properties")?;
    for name in NAMES {
        values.insert(name.into(), match raw.get(name) {
            Some(Json::Str(s)) => Some(s.clone()),
            Some(Json::Null) => None,
            _ => {
                return Err("Invalid property".into());
            }
        });
    }
    Ok(FxPropertiesSnapshot {
        device_id: id.into(),
        owner: string("owner")?.into(),
        acl: string("acl")?.into(),
        mode: ApoMode::parse(string("mode")?).ok_or("Invalid mode")?,
        flags: eqapo_core::sim::flags_from_json(v.get("flags"))?,
        attached: v.get("attached").and_then(Json::as_bool).ok_or("Invalid snapshot")?,
        values,
    })
}

fn baseline(id: &str) -> Result<PathBuf, String> {
    endpoint_key(id)?;
    Ok(crate::attach_files(&state()?, id)[0].clone())
}

pub struct Registry;
impl Registry {
    fn read(id: &str) -> Result<FxPropertiesSnapshot, String> {
        Self::properties(id)?.ok_or_else(|| "Missing FxProperties".into())
    }

    fn properties(id: &str) -> Result<Option<FxPropertiesSnapshot>, String> {
        let path = format!(r"{}\FxProperties", endpoint_key(id)?);
        let Some(key) = Key::open(MACHINE, &path, false)? else { return Ok(None) };
        let mut values = BTreeMap::<String, _>::new();
        for name in NAMES {
            values.insert(name.into(), key.get(name)?);
        }
        let has = |name: &str, clsid: &str|
            values[name].as_deref().is_some_and(|s| s.eq_ignore_ascii_case(clsid));
        let mode = if has(EFX, POSTMIX_CLSID) {
            ApoMode::SfxEfx
        } else if has(SFX, PREMIX_CLSID) || has(MFX, POSTMIX_CLSID) {
            ApoMode::SfxMfx
        } else {
            ApoMode::LfxGfx
        };
        let pre = has(LFX, PREMIX_CLSID) || has(SFX, PREMIX_CLSID);
        let post = has(GFX, POSTMIX_CLSID) || has(MFX, POSTMIX_CLSID) || has(EFX, POSTMIX_CLSID);
        let flags = if pre || post {
            TroubleshootingFlags {
                install_pre_mix: pre,
                install_post_mix: post,
                use_original_pre_mix: values[CHILD_LFX].is_some(),
                use_original_post_mix: values[CHILD_GFX].is_some(),
                allow_silent_buffer_modification: values[NAMES[7]].as_deref() == Some("1"),
            }
        } else {
            TroubleshootingFlags::default()
        };
        let acl = security(&format!(r"MACHINE\{path}"), 4)?;
        let owner = acl.split_once("D:").ok_or("Missing registry ACL")?.0.to_string();
        Ok(Some(FxPropertiesSnapshot {
            device_id: id.into(),
            values,
            owner,
            acl,
            attached: pre || post,
            mode,
            flags,
        }))
    }

    fn replace(s: &FxPropertiesSnapshot, restoring: bool) -> Result<(), String> {
        let id = &s.device_id;
        let current = Self::read(id)?;
        if current.owner != s.owner || current.acl != s.acl {
            return Err("FxProperties security changed".into());
        }
        let key = Key::open(MACHINE, &format!(r"{}\FxProperties", endpoint_key(id)?), true)?.ok_or(
            "endpoint_removed"
        )?;
        for name in NAMES {
            let value = s.values.get(name).ok_or("Incomplete snapshot")?;
            if &current.values[name] != value {
                if !restoring && !wasapi_win::present(id) {
                    return Err("endpoint_removed".into());
                }
                key.set(name, value.as_deref())?;
            }
        }
        if Self::read(id)?.values != s.values {
            return Err("FxProperties readback failed".into());
        }
        Ok(())
    }

    fn enumerate() -> Result<Vec<AudioDevice>, String> {
        crate::collect_devices(wasapi_win::endpoints(), |id| {
            let path = format!(r"{}\Properties", endpoint_key(id)?);
            let name = match Key::open(MACHINE, &path, false)? {
                Some(k) => k.get("{a45c254e-df1c-4efd-8020-67d146a850e0},14")?,
                None => None,
            };
            Ok((name, Self::properties(id)?))
        })
    }

    pub fn devices(&self) -> Result<Json, String> {
        let devices = Self::enumerate()?.into_iter().map(|d| object([
            ("id", Json::Str(d.id)),
            ("name", Json::Str(d.name)),
            ("flow", json::s(d.flow.as_str())),
            ("is_default", json::b(d.is_default)),
            ("attached", json::b(d.attached)),
            ("mode", json::s(d.mode.as_str())),
            ("flags", flags_json(&d.flags)),
        ])).collect();
        Ok(object([("devices", Json::Arr(devices))]))
    }
}

impl ApoRegistryBackend for Registry {
    // The core trait has no error channel. Native IPC uses the fallible API above.
    fn list_devices(&self) -> Vec<AudioDevice> {
        Self::enumerate().unwrap_or_else(|error| {
            eprintln!("Audio enumeration failed: {error}");
            Vec::new()
        })
    }

    fn snapshot(&self, id: &str) -> Result<FxPropertiesSnapshot, String> {
        if !wasapi_win::present(id) {
            return Err("endpoint_removed".into());
        }
        Self::read(id)
    }

    fn apply(
        &mut self,
        id: &str,
        mode: ApoMode,
        flags: &TroubleshootingFlags
    ) -> Result<(), String> {
        let path = baseline(id)?;
        if !path.try_exists().map_err(io)? {
            save(&path, encode(&self.snapshot(id)?).stringify().as_bytes())?;
        }
        let mut s = decode(&load(&path)?)?;
        if s.device_id != id {
            return Err("Incorrect original endpoint".into());
        }
        s.values = hook_values(&s, mode, flags);
        Self::replace(&s, false)
    }

    fn restore(&mut self, s: &FxPropertiesSnapshot) -> Result<(), String> {
        Self::replace(s, true)
    }

    fn verify_hook(&self, id: &str, attached: bool) -> Result<(), String> {
        if self.snapshot(id)?.attached != attached {
            return Err("Hook verification failed".into());
        }
        Ok(())
    }

    fn detach(&mut self, id: &str) -> Result<(), String> {
        let s = decode(&load(&baseline(id)?)?)?;
        if s.device_id != id {
            return Err("Incorrect original endpoint".into());
        }
        Self::replace(&s, false)
    }
}

/// Seal both backup lifetimes before either the core or the registry creates files.
fn checkpoint(path: &Path, id: &str, config: &Path, expect: bool) -> Result<(), String> {
    if path.try_exists().map_err(io)? { return Err("Recovery pending".into()); }
    let mut snapshot = encode(&Registry.snapshot(id)?);
    let fields = snapshot.as_obj_mut().unwrap();
    fields.insert("expect".into(), json::b(expect));
    if expect && path.ends_with("transaction") {
        fields.insert("probe".into(), Json::Str(probe_name()));
    }
    let [fx, cfg] = crate::existing_backups(path.parent().ok_or("Missing state directory")?, id).map_err(io)?;
    fields.insert("had_fx".into(), json::b(fx));
    fields.insert("had_config".into(), json::b(cfg));
    let mut bytes = snapshot.stringify().into_bytes();
    bytes.push(b'\n');
    bytes.extend(fs::read(config).map_err(io)?);
    save(path, &bytes)
}

/// Revalidate the core's working copies before any restore writes. A completed
/// core rollback can skip a second restart, but must pass the same readback.
fn rollback(path: &Path, config: &Path, already_restored: bool) -> Result<(), String> {
    let bytes = load(path)?;
    let split = bytes.iter().position(|b| *b == b'\n').ok_or("Invalid rollback data")?;
    let s = decode(&bytes[..split])?;
    let meta = json::parse(std::str::from_utf8(&bytes[..split]).map_err(|_| "Invalid rollback data")?)?;
    let flag = |name| meta.get(name).and_then(Json::as_bool).ok_or("Invalid checkpoint");
    let existed = [flag("had_fx")?, flag("had_config")?];
    let cfg = &bytes[split + 1..];
    if path.ends_with("transaction") {
        let journal = path.with_file_name("apply.journal");
        let sidecar = path.with_file_name("apply.journal.cfg");
        if journal.try_exists().map_err(io)? &&
            !crate::journal_matches(&s, cfg, flag("expect")?, &fs::read(journal).map_err(io)?) {
            return Err("Journal rejected".into());
        }
        if sidecar.try_exists().map_err(io)? && fs::read(sidecar).map_err(io)? != cfg {
            return Err("Journal config rejected".into());
        }
        if let Some(name) = meta.get("probe").and_then(Json::as_str) {
            if let Some(key) = Key::open(MACHINE, APO, true)? {
                clear_probe(&key, name)?;
            }
        }
    }
    let mut services = Services::open().map_err(message)?;
    if !already_restored {
        Registry.restore(&s)?;
        restore_config_bytes(config, cfg).map_err(io)?;
        services.restart_audio_stack(&s.device_id).map_err(message)?;
    }
    if Registry::read(&s.device_id)? != s || fs::read(config).map_err(io)? != cfg ||
        !services.services_running() {
        return Err("Recovery incomplete. Journal retained.".into());
    }
    crate::finish_recovery(path, Some((&s.device_id, existed))).map_err(io)
}

fn message(e: AudioError) -> String {
    match e {
        AudioError::EndpointRemoved | AudioError::DeviceNotFound => "endpoint_removed".into(),
        AudioError::ServiceLocked => "service_locked".into(),
        AudioError::VerificationFailed => "verification_failed".into(),
        _ => e.message(),
    }
}

fn read_eq(path: &Path) -> Result<EqConfig, String> {
    Ok(parse_config(&fs::read_to_string(path).map_err(io)?))
}

pub fn eq() -> Result<Json, String> {
    Ok(eqapo_core::sim::eq_to_json(&read_eq(&config_path()?)?, 0))
}
struct Backend {
    state: PathBuf,
    config: PathBuf,
}

impl Backend {
    fn apply(&self, id: &str, m: ApoMode, f: &TroubleshootingFlags, a: bool) -> Result<(), String> {
        let mut services = Services::open().map_err(message)?;
        services.verify = a.then(|| f.clone());
        let cfg = read_eq(&self.config)?;
        let record = self.state.join("transaction");
        let original = baseline(id)?;
        if original.try_exists().map_err(io)? && decode(&load(&original)?)?.device_id != id {
            return Err("Invalid original".into());
        }
        if !wasapi_win::present(id) {
            return Err("endpoint_removed".into());
        }
        checkpoint(&record, id, &self.config, a)?;
        let result = eqapo_core::apply_with_rollback(
            &mut Registry,
            &mut services,
            &self.config,
            &self.state,
            id,
            m,
            f,
            a,
            &cfg
        );
        if self.state.join("apply.journal").try_exists().map_err(io)? {
            return Err("Recovery incomplete. Journal retained.".into());
        }
        if let Err(error) = result {
            rollback(&record, &self.config, true)?;
            return Err(message(error));
        }
        crate::finish_recovery(&record, None).map_err(io)?;
        if !a {
            fs::remove_file(original).map_err(io)?;
        }
        Ok(())
    }

    fn wizard(&self, action: &str, id: Option<String>) -> Result<i32, String> {
        let session = session_path()?;
        let snapshot = self.state.join("wizard.original");
        let previous = current_session()?;
        if let Some(prev) = &previous {
            if id.as_ref().is_some_and(|requested| requested != &prev.device_id) {
                return Err("Wizard endpoint changed".into());
            }
            // Unpublish before changing the hook. A crash now leaves an orphan
            // which the next locked command must restore before doing anything.
            fs::remove_file(&session).map_err(io)?;
        }
        let mut wizard = AutoWizard::resume(
            Backend { state: self.state.clone(), config: self.config.clone() }, previous
        );
        let result = (|| {
            if action != "cancel" && wizard.session().is_some_and(|s| !wasapi_win::present(&s.device_id)) {
                return Err("endpoint_removed".to_string());
            }
            let s = match action {
                "start" => wizard.start(id.as_deref().ok_or("Missing endpoint")?),
                "confirm_heard" => wizard.confirm_heard(),
                "report_not_heard" => wizard.report_not_heard(),
                "cancel" => wizard.cancel(),
                _ => return Err("Invalid action".into()),
            }.map_err(message)?;
            match s.phase {
                WizardPhase::Eq => {
                    let mut data = vec![s.mode_index as u8];
                    data.extend(s.device_id.as_bytes());
                    protected_install(&session.with_extension("pending"))?;
                    save(&session, &data)?;
                }
                WizardPhase::Saved => fs::remove_file(&snapshot).map_err(io)?,
                _ => {}
            }
            Ok(if s.phase == WizardPhase::Failed { 13 } else { 10 + s.mode_index as i32 })
        })();
        crate::finish_wizard_step(&self.state, result, || rollback(&snapshot, &self.config, false))
    }
}

// This read-only status contains no config or rollback data. Its directory
// grants write access only to administrators, even across host restarts.
fn session_path() -> Result<PathBuf, String> {
    let path = installer::installed()?.join("wizard.session");
    protected_install(&path)?;
    Ok(path)
}

pub fn current_session() -> Result<Option<WizardSession>, String> {
    let path = session_path()?;
    if !path.try_exists().map_err(io)? { return Ok(None); }
    let bytes = fs::read(path).map_err(io)?;
    let session = crate::wizard_session(trusted_record_for_status(&bytes)?)?;
    endpoint_key(&session.device_id)?;
    Ok(Some(session))
}

fn trusted_record_for_status(bytes: &[u8]) -> Result<&[u8], String> {
    let payload = bytes.get(32..).ok_or("Incomplete wizard status")?;
    if bytes[..32] != sha256(payload)? { return Err("Invalid wizard status".into()); }
    Ok(payload)
}

impl WizardHost for Backend {
    fn snapshot_pre_wizard(&mut self, id: &str) -> Result<(), AudioError> {
        checkpoint(&self.state.join("wizard.original"), id, &self.config, true).map_err(AudioError::Other)
    }

    fn apply_mode(&mut self, id: &str, m: ApoMode) -> Result<(), AudioError> {
        self.apply(id, m, &TroubleshootingFlags::default(), true).map_err(AudioError::Other)
    }

    fn play_ab(&mut self, id: &str, on: bool) -> Result<(), AudioError> {
        if !self.device_present(id) {
            return Err(AudioError::EndpointRemoved);
        }
        crate::audition(&self.config, &self.state, on, || {
            std::thread::sleep(std::time::Duration::from_millis(120));
            wasapi_win::play(id)
        }).map_err(AudioError::Other)
    }

    fn restore_pre_wizard(&mut self) -> Result<(), AudioError> {
        crate::restore_pre_wizard_guarded(&self.state, || {
            rollback(&self.state.join("wizard.original"), &self.config, false)
        })
        .map_err(AudioError::Other)
    }

    fn device_present(&self, id: &str) -> bool {
        id.starts_with("{0.0.0.") && wasapi_win::present(id)
    }

    fn force_all_modes_fail(&self) -> bool {
        false
    }
}

/// A filtered user SID must not own the files created by this single-use elevated process.
pub(crate) fn set_admin_owner() -> Result<(), String> {
    unsafe {
        let mut sid = [0u32; 17];
        let mut size = 68;
        let mut token = 0;
        // WinBuiltinAdministratorsSid, TOKEN_ADJUST_DEFAULT, TokenOwner.
        if CreateWellKnownSid(26, 0, sid.as_mut_ptr(), &mut size) == 0 ||
            OpenProcessToken(usize::MAX, 0x80, &mut token) == 0 {
            return Err(last());
        }
        let owner = sid.as_ptr() as usize;
        let result = SetTokenInformation(token, 4, &owner, std::mem::size_of::<usize>() as u32);
        let error = last();
        CloseHandle(token);
        if result == 0 { return Err(error); }
        Ok(())
    }
}

/// Serialize all helper processes with a non-shared handle in protected storage.
pub fn execute(command: AudioCommand) -> Result<i32, String> {
    if installer::require_unelevated().is_ok() { return Err("Administrator approval required".into()); }
    command.check_endpoint(wasapi_win::present)?;
    let config = config_path()?;
    set_admin_owner()?;
    let state = state()?;
    let _guard = fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(state.join("lock"))
        .map_err(io)?;
    let b = Backend { config, state };
    let transaction = b.state.join("transaction");
    let journal = b.state.join("apply.journal");
    if transaction.try_exists().map_err(io)? {
        rollback(&transaction, &b.config, false)?;
    } else if journal.try_exists().map_err(io)? || b.state.join("apply.journal.cfg").try_exists().map_err(io)? {
        return Err("Unsealed journal".into());
    }
    let original = b.state.join("wizard.original");
    crate::wizard_gate(&command, current_session()?.is_some(), original.try_exists().map_err(io)?,
        || rollback(&original, &b.config, false))?;
    match command {
        AudioCommand::Read => println!("{}", eq()?.stringify()),
        AudioCommand::Write(c) => {
            let old = fs::read(&b.config).map_err(io)?;
            save(&b.state.join("config.original"), &old)?;
            eqapo_core::atomic_write_config(&b.config, &c, &b.state).map_err(io)?;
        }
        AudioCommand::Restore =>
            restore_config_bytes(&b.config, &load(&b.state.join("config.original"))?).map_err(io)?,
        AudioCommand::Apply(id, m, f, a) => b.apply(&id, m, &f, a)?,
        AudioCommand::Wizard(action, id) => {
            return b.wizard(&action, id);
        }
    }
    Ok(0)
}

/// Arguments use a restricted alphabet, so no shell quoting or paths cross UAC.
pub fn invoke(op: &str, input: &str) -> Result<i32, String> {
    crate::audio_command(op, input)?.check_endpoint(wasapi_win::present)?;
    let path = installer::installed()?.join(installer::FILES[2]);
    protected_install(&path)?;
    let _lease = installer::lock(&path)?;
    if sha256(&fs::read(&path).map_err(io)?)? != installer::pin(option_env!("EQAPO_HELPER_SHA256"))? {
        return Err("Installed helper failed verification".into());
    }
    let compact = crate::body(input)?.stringify();
    let hex: String = compact
        .bytes()
        .map(|b| format!("{b:02x}"))
        .collect();
    if hex.len() > 32000 {
        return Err("Request exceeds Windows process argument limit".into());
    }
    match installer::elevate(&path, &format!("{op} {hex}"))? {
        code @ (0 | 10..=13) => Ok(code),
        2 => Err("endpoint_removed".into()),
        3 => Err("service_locked".into()),
        4 => Err("verification_failed".into()),
        5 => Err("Finish or cancel the active wizard first".into()),
        _ => Err("Audio operation failed. Check the installation and recovery storage.".into()),
    }
}

// Equalizer APO's DeviceTestPipeName protocol sends one short JSON message
// per connection. The audio engine flushes the pipe synchronously, so drain
// it on a separate thread while SCM restarts and WASAPI opens the endpoint.
#[link(name = "kernel32")]
extern "system" {
    fn CreateNamedPipeW(name: *const u16, open: u32, mode: u32, instances: u32,
        out_size: u32, in_size: u32, timeout: u32, security: *const Security) -> usize;
    fn ConnectNamedPipe(pipe: usize, overlapped: usize) -> i32;
    fn DisconnectNamedPipe(pipe: usize) -> i32;
    fn ReadFile(pipe: usize, data: *mut u8, size: u32, count: *mut u32, overlapped: usize) -> i32;
}

struct TestPipe(usize);
impl Drop for TestPipe {
    fn drop(&mut self) {
        // SAFETY: this object owns the successful CreateNamedPipe handle.
        unsafe { CloseHandle(self.0); }
    }
}

impl TestPipe {
    fn open(name: &str) -> Result<Self, String> {
        // SAFETY: the descriptor and name live through CreateNamedPipeW.
        unsafe {
            let mut sa = Security { size: std::mem::size_of::<Security>() as u32,
                descriptor: 0, inherit: 0 };
            // Only Local Service (audiodg), SYSTEM and administrators can send.
            let acl = wide("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GW;;;LS)");
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                acl.as_ptr(), 1, &mut sa.descriptor, null_mut()) == 0 {
                return Err(last());
            }
            // PIPE_ACCESS_INBOUND (0x1) | FILE_FLAG_FIRST_PIPE_INSTANCE (0x80000), local-only, message, nonblocking.
            let pipe = CreateNamedPipeW(wide(&format!(r"\\.\pipe\{name}")).as_ptr(),
                TEST_PIPE_OPEN_MODE, 0xf, 1, 0, 1024, 0, &sa);
            let error = last();
            LocalFree(sa.descriptor);
            if pipe == usize::MAX { return Err(error); }
            Ok(Self(pipe))
        }
    }

    fn drain(self, id: String, stop: std::sync::mpsc::Receiver<()>) -> crate::Reload {
        let mut events = crate::Reload::default();
        let mut data = [0u8; 1024];
        let mut connected = false;
        while matches!(stop.recv_timeout(std::time::Duration::from_millis(2)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)) {
            // SAFETY: one thread owns this nonblocking pipe and the entire buffer.
            unsafe {
                if !connected {
                    // NOWAIT: success or ERROR_PIPE_CONNECTED means a client is ready.
                    if ConnectNamedPipe(self.0, 0) != 0 {
                        connected = true;
                    } else {
                        match std::io::Error::last_os_error().raw_os_error() {
                            Some(535) => connected = true, // ERROR_PIPE_CONNECTED
                            Some(536) => continue, // ERROR_PIPE_LISTENING
                            Some(232) => { DisconnectNamedPipe(self.0); continue; }
                            _ => break,
                        }
                    }
                }
                let mut count = 0;
                if ReadFile(self.0, data.as_mut_ptr(), data.len() as u32, &mut count, 0) != 0 {
                    if let Ok(message) = std::str::from_utf8(&data[..count as usize]) {
                        events.observe(&id, message);
                    }
                } else if std::io::Error::last_os_error().raw_os_error() == Some(232) {
                    continue; // Connected, no data yet.
                }
                DisconnectNamedPipe(self.0);
                connected = false;
            }
        }
        events
    }
}

const TEST_PIPE: &str = "DeviceTestPipeName";

fn probe_name() -> String {
    format!("EqApoModern-{}", std::process::id())
}

fn clear_probe(key: &Key, name: &str) -> Result<(), String> {
    if key.get(TEST_PIPE)?.as_deref() == Some(name) {
        key.set(TEST_PIPE, None)?;
    }
    Ok(())
}

pub(crate) struct ReloadProbe {
    key: Key,
    name: String,
    stop: std::sync::mpsc::Sender<()>,
    reader: Option<std::thread::JoinHandle<crate::Reload>>,
}

impl ReloadProbe {
    pub fn start(id: &str) -> Result<Self, String> {
        let key = Key::open(MACHINE, APO, true)?.ok_or("Equalizer APO missing")?;
        if key.get(TEST_PIPE)?.is_some() { return Err("Another APO test is active".into()); }
        let name = probe_name();
        let pipe = TestPipe::open(&name)?;
        let (stop, rx) = std::sync::mpsc::channel();
        let id = id.to_owned();
        let reader = std::thread::Builder::new().spawn(move || pipe.drain(id, rx)).map_err(io)?;
        key.set(TEST_PIPE, Some(&name))?;
        Ok(Self { key, name, stop, reader: Some(reader) })
    }

    pub fn finish(mut self, flags: &TroubleshootingFlags) -> bool {
        if clear_probe(&self.key, &self.name).is_err() { return false; }
        let _ = self.stop.send(());
        self.reader.take().unwrap().join().is_ok_and(|events| events.loaded(flags))
    }
}

impl Drop for ReloadProbe {
    fn drop(&mut self) {
        if let Some(reader) = self.reader.take() {
            let _ = clear_probe(&self.key, &self.name);
            let _ = self.stop.send(());
            let _ = reader.join();
        }
    }
}
