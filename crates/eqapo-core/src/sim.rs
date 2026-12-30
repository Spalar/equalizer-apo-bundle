//! In-process simulator backend, fixtures, and the seven injectable faults.

use crate::audio_service::{
    apply_with_rollback, recover_from_journal, write_journal, AudioError, AudioHost,
};
use crate::config::{
    atomic_write_config, parse_config, restore_config_bytes, serialize_config, BandMode, EqConfig,
    BAND15_HZ, BAND31_HZ,
};
use crate::json::{self, Json};
use crate::logging::JsonLogger;
use crate::registry::{
    apply_mode_values, ApoMode, ApoRegistryBackend, AudioDevice, DeviceFlow, FxPropertiesSnapshot,
    TroubleshootingFlags, CHILD_GFX, CHILD_LFX, EFX, GFX, LFX, MFX, SFX,
};
use crate::wizard::{AutoWizard, WizardHost, WizardPhase, WizardSession};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

/// Simulator-only fixture names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fixture {
    Default,
    Empty,
    Prior,
}

impl Fixture {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "default" => Some(Fixture::Default),
            "empty" => Some(Fixture::Empty),
            "prior" => Some(Fixture::Prior),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Fixture::Default => "default",
            Fixture::Empty => "empty",
            Fixture::Prior => "prior",
        }
    }
}

/// The seven injectable simulator faults.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fault {
    UacCancel,
    ServiceLock,
    AllModesFail,
    InstallerPresent,
    InstallerFailure,
    EndpointRemoved,
    WriteFailure,
}

impl Fault {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "uac_cancel" => Some(Fault::UacCancel),
            "service_lock" => Some(Fault::ServiceLock),
            "all_modes_fail" => Some(Fault::AllModesFail),
            "installer_present" => Some(Fault::InstallerPresent),
            "installer_failure" => Some(Fault::InstallerFailure),
            "endpoint_removed" => Some(Fault::EndpointRemoved),
            "write_failure" => Some(Fault::WriteFailure),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Fault::UacCancel => "uac_cancel",
            Fault::ServiceLock => "service_lock",
            Fault::AllModesFail => "all_modes_fail",
            Fault::InstallerPresent => "installer_present",
            Fault::InstallerFailure => "installer_failure",
            Fault::EndpointRemoved => "endpoint_removed",
            Fault::WriteFailure => "write_failure",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct DeviceState {
    info: AudioDevice,
    values: BTreeMap<String, Option<String>>,
    owner: String,
    acl: String,
}

#[derive(Clone, Debug)]
struct TrayState {
    bypass: bool,
    launch_at_startup: bool,
    run_value: String,
    session_alive: bool,
}

#[derive(Clone, Debug)]
struct InstallerState {
    present: bool,
    stage: String,
    progress: u8,
    error: Option<String>,
    launched: bool,
}

#[derive(Clone, Debug)]
struct SavedWorld {
    devices: BTreeMap<String, DeviceState>,
    eq: EqConfig,
    config_bytes: Vec<u8>,
    services_running: bool,
    pre_attach: BTreeMap<String, SavedAttach>,
    pre_attach_files: BTreeMap<String, Vec<u8>>,
}

struct SimState {
    fixture: Fixture,
    root: PathBuf,
    config_path: PathBuf,
    state_dir: PathBuf,
    devices: BTreeMap<String, DeviceState>,
    removed: BTreeMap<String, DeviceState>,
    eq: EqConfig,
    services_running: bool,
    faults: BTreeSet<Fault>,
    lock_failures_left: u8,
    lock_attempts: u8,
    trace: Vec<String>,
    tray: TrayState,
    installer: InstallerState,
    wizard: Option<WizardSession>,
    wizard_trial: u64,
    pre_wizard: Option<SavedWorld>,
    pre_attach: BTreeMap<String, SavedAttach>,
    journal_owner: String,
    journal_acl: String,
    journal_reparse: bool,
    logger: JsonLogger,
}

#[derive(Clone, Debug)]
struct SavedAttach {
    snapshot: FxPropertiesSnapshot,
    config_bytes: Vec<u8>,
}

/// Thread-safe simulator engine.
pub struct SimEngine {
    inner: Mutex<SimState>,
}

impl SimEngine {
    pub fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "eqapo-sim-{}-{}",
            std::process::id(),
            unique_stamp()
        ));
        let engine = Self {
            inner: Mutex::new(SimState::blank(root)),
        };
        engine.load_fixture(Fixture::Default).ok();
        engine
    }

    pub fn load_fixture(&self, fixture: Fixture) -> Result<Json, String> {
        let mut state = self.lock();
        state.replace_fixture(fixture)?;
        Ok(state.snapshot_json())
    }

    pub fn snapshot(&self) -> Json {
        self.lock().snapshot_json()
    }

    pub fn inject_fault(&self, fault: Fault) -> Result<Json, String> {
        let mut state = self.lock();
        state.faults.insert(fault);
        if fault == Fault::ServiceLock {
            state.lock_failures_left = 3;
            state.lock_attempts = 0;
        }
        if fault == Fault::InstallerPresent {
            state.installer.present = true;
            state.installer.stage = "present".into();
        }
        state.trace.push(format!("fault {}", fault.as_str()));
        Ok(state.snapshot_json())
    }

    pub fn health(&self) -> Json {
        let mut obj = Json::obj();
        let map = obj.as_obj_mut().unwrap();
        map.insert("ok".into(), json::b(true));
        map.insert("service".into(), json::s("eqapo-sim-server"));
        obj
    }

    pub fn get_eq(&self) -> Json {
        eq_to_json(&self.lock().eq, 0)
    }

    pub fn put_eq(&self, cfg: EqConfig) -> Result<Json, AudioError> {
        self.lock().write_eq(cfg)
    }

    pub fn devices(&self) -> Json {
        self.lock().devices_json()
    }

    pub fn apply(
        &self,
        device_id: &str,
        mode: ApoMode,
        flags: TroubleshootingFlags,
        attach: bool,
    ) -> Result<Json, AudioError> {
        self.lock().apply_device(device_id, mode, flags, attach)
    }

    pub fn wizard_action(&self, action: &str, device_id: Option<&str>) -> Result<Json, AudioError> {
        self.lock().wizard_action(action, device_id)
    }

    pub fn get_tray(&self) -> Json {
        self.lock().tray_json()
    }

    pub fn put_tray(&self, bypass: Option<bool>, launch: Option<bool>) -> Result<Json, AudioError> {
        let mut state = self.lock();
        if let Some(v) = bypass {
            let mut eq = state.eq.clone();
            eq.enabled = !v;
            state.write_eq(eq)?;
        }
        if let Some(v) = launch {
            state.tray.launch_at_startup = v;
            state.tray.run_value = quoted_app_path();
        }
        Ok(state.tray_json())
    }

    pub fn exit_tray(&self) -> Json {
        let mut state = self.lock();
        state.tray.session_alive = false;
        state.trace.push("tray exit".into());
        state.tray_json()
    }

    pub fn installer_status(&self) -> Json {
        self.lock().installer_json()
    }

    pub fn installer_start(&self) -> Result<Json, AudioError> {
        self.lock().installer_start()
    }

    pub fn installer_reset(&self) -> Json {
        let mut state = self.lock();
        state.installer = InstallerState::fresh(state.faults.contains(&Fault::InstallerPresent));
        state.trace.push("installer reset".into());
        state.installer_json()
    }

    pub fn installer_launch(&self) -> Result<Json, AudioError> {
        let mut state = self.lock();
        if state.installer.stage != "complete" {
            return Err(AudioError::Other(
                "Launch is available only after a successful install.".into(),
            ));
        }
        state.installer.launched = true;
        state.trace.push("installer launch".into());
        Ok(state.installer_json())
    }

    pub fn interrupt_apply(&self, device_id: &str) -> Result<(), AudioError> {
        self.lock().interrupt_apply(device_id)
    }

    pub fn recover_journal(&self) -> Result<(), AudioError> {
        self.lock().recover_journal()
    }

    pub fn set_journal_trust(&self, owner: &str, acl: &str, reparse: bool) {
        let mut state = self.lock();
        state.journal_owner = owner.into();
        state.journal_acl = acl.into();
        state.journal_reparse = reparse;
    }

    pub fn config_bytes(&self) -> Vec<u8> {
        let state = self.lock();
        fs::read(&state.config_path).unwrap_or_default()
    }

    pub fn seed_config_bytes(&self, bytes: &[u8]) {
        let mut state = self.lock();
        let _ = fs::write(&state.config_path, bytes);
        state.eq = parse_config(&String::from_utf8_lossy(bytes));
    }

    pub fn lock_attempts(&self) -> u8 {
        self.lock().lock_attempts
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, SimState> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Default for SimEngine {
    fn default() -> Self {
        Self::new()
    }
}

struct SimHandle<'a> {
    cell: &'a RefCell<SimState>,
}

impl ApoRegistryBackend for SimHandle<'_> {
    fn list_devices(&self) -> Vec<AudioDevice> {
        ApoRegistryBackend::list_devices(&*self.cell.borrow())
    }
    fn snapshot(&self, device_id: &str) -> Result<FxPropertiesSnapshot, String> {
        ApoRegistryBackend::snapshot(&*self.cell.borrow(), device_id)
    }
    fn apply(
        &mut self,
        device_id: &str,
        mode: ApoMode,
        flags: &TroubleshootingFlags,
    ) -> Result<(), String> {
        ApoRegistryBackend::apply(&mut *self.cell.borrow_mut(), device_id, mode, flags)
    }
    fn restore(&mut self, snapshot: &FxPropertiesSnapshot) -> Result<(), String> {
        ApoRegistryBackend::restore(&mut *self.cell.borrow_mut(), snapshot)
    }
    fn verify_hook(&self, device_id: &str, attached: bool) -> Result<(), String> {
        ApoRegistryBackend::verify_hook(&*self.cell.borrow(), device_id, attached)
    }
    fn detach(&mut self, device_id: &str) -> Result<(), String> {
        ApoRegistryBackend::detach(&mut *self.cell.borrow_mut(), device_id)
    }
}

impl AudioHost for SimHandle<'_> {
    fn restart_audio_stack(&mut self, device_id: &str) -> Result<(), AudioError> {
        AudioHost::restart_audio_stack(&mut *self.cell.borrow_mut(), device_id)
    }
    fn services_running(&self) -> bool {
        AudioHost::services_running(&*self.cell.borrow())
    }
    fn apo_loaded(&self, device_id: &str) -> bool {
        AudioHost::apo_loaded(&*self.cell.borrow(), device_id)
    }
    fn device_present(&self, device_id: &str) -> bool {
        AudioHost::device_present(&*self.cell.borrow(), device_id)
    }
    fn uac_allowed(&mut self) -> Result<(), AudioError> {
        AudioHost::uac_allowed(&mut *self.cell.borrow_mut())
    }
}

impl WizardHost for SimHandle<'_> {
    fn snapshot_pre_wizard(&mut self, _device_id: &str) -> Result<(), AudioError> {
        let mut state = self.cell.borrow_mut();
        state.pre_wizard = Some(state.save_world());
        Ok(())
    }
    fn apply_mode(&mut self, device_id: &str, mode: ApoMode) -> Result<(), AudioError> {
        let (config_path, state_dir, eq, write_failure) = {
            let state = self.cell.borrow();
            (
                state.config_path.clone(),
                state.state_dir.clone(),
                state.eq.clone(),
                state.faults.contains(&Fault::WriteFailure),
            )
        };
        if write_failure {
            return Err(AudioError::WriteFailure);
        }
        let mut registry = SimHandle { cell: self.cell };
        let mut host = SimHandle { cell: self.cell };
        apply_with_rollback(
            &mut registry,
            &mut host,
            &config_path,
            &state_dir,
            device_id,
            mode,
            &TroubleshootingFlags::default(),
            true,
            &eq,
        )
    }
    fn play_ab(&mut self, device_id: &str, eq_on: bool) -> Result<(), AudioError> {
        let mut state = self.cell.borrow_mut();
        state.trace.push(format!(
            "wizard play {device_id} {}",
            if eq_on { "eq" } else { "bypass" }
        ));
        Ok(())
    }
    fn restore_pre_wizard(&mut self) -> Result<(), AudioError> {
        self.cell.borrow_mut().restore_world()
    }
    fn device_present(&self, device_id: &str) -> bool {
        AudioHost::device_present(&*self.cell.borrow(), device_id)
    }
    fn force_all_modes_fail(&self) -> bool {
        self.cell.borrow().faults.contains(&Fault::AllModesFail)
    }
}

impl SimState {
    fn blank(root: PathBuf) -> Self {
        Self {
            fixture: Fixture::Default,
            config_path: root.join("config.txt"),
            state_dir: root.join("state"),
            logger: JsonLogger::new(root.join("logs")),
            root,
            devices: BTreeMap::new(),
            removed: BTreeMap::new(),
            eq: EqConfig::flat_15(),
            services_running: true,
            faults: BTreeSet::new(),
            lock_failures_left: 0,
            lock_attempts: 0,
            trace: Vec::new(),
            tray: fresh_tray(),
            installer: InstallerState::fresh(false),
            wizard: None,
            wizard_trial: 0,
            pre_wizard: None,
            pre_attach: BTreeMap::new(),
            journal_owner: "Administrators".into(),
            journal_acl: "admin-write".into(),
            journal_reparse: false,
        }
    }

    fn replace_fixture(&mut self, fixture: Fixture) -> Result<(), String> {
        let _ = fs::remove_dir_all(&self.root);
        fs::create_dir_all(&self.state_dir).map_err(|e| e.to_string())?;
        self.fixture = fixture;
        self.devices.clear();
        self.removed.clear();
        self.faults.clear();
        self.lock_failures_left = 0;
        self.lock_attempts = 0;
        self.trace.clear();
        self.wizard = None;
        self.pre_wizard = None;
        self.pre_attach.clear();
        self.services_running = true;
        self.tray = fresh_tray();
        self.installer = InstallerState::fresh(false);
        self.journal_owner = "Administrators".into();
        self.journal_acl = "admin-write".into();
        self.journal_reparse = false;
        match fixture {
            Fixture::Empty => self.eq = EqConfig::flat_15(),
            Fixture::Default | Fixture::Prior => {
                self.devices
                    .insert("AI-01".into(), default_playback("AI-01", "Speakers", true));
                self.devices
                    .insert("AI-04".into(), default_playback("AI-04", "Headphones", false));
                self.devices
                    .insert("MIC-01".into(), default_capture("MIC-01", "Microphone", true));
                self.eq = EqConfig::flat_15();
                if fixture == Fixture::Prior {
                    self.eq.preamp = -4.0;
                    self.eq.preset_name = "prior".into();
                    if let Some(dev) = self.devices.get_mut("AI-04") {
                        apply_prior_ai04(dev);
                    }
                }
            }
        }
        let extra = if fixture == Fixture::Prior {
            "Include: custom.txt\n"
        } else {
            ""
        };
        fs::write(&self.config_path, serialize_config(&self.eq, extra))
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn write_eq(&mut self, mut cfg: EqConfig) -> Result<Json, AudioError> {
        cfg.clamp();
        if self.faults.contains(&Fault::WriteFailure) {
            self.trace.push("write_failure".into());
            self.logger.log("config_write", json::s("write_failure"));
            return Err(AudioError::WriteFailure);
        }
        let started = atomic_write_config(&self.config_path, &cfg, &self.state_dir)
            .map_err(|_| AudioError::WriteFailure)?;
        self.eq = cfg;
        self.tray.bypass = !self.eq.enabled;
        self.trace.push("config write".into());
        self.logger.log("config_write", json::n(started as f64));
        Ok(eq_to_json(&self.eq, started))
    }

    fn apply_device(
        &mut self,
        device_id: &str,
        mode: ApoMode,
        flags: TroubleshootingFlags,
        attach: bool,
    ) -> Result<Json, AudioError> {
        if self.faults.contains(&Fault::WriteFailure) && attach {
            self.trace.push("write_failure".into());
            return Err(AudioError::WriteFailure);
        }
        let config_path = self.config_path.clone();
        let state_dir = self.state_dir.clone();
        let eq = self.eq.clone();
        let saved_pre_attach = self.pre_attach.clone();
        let saved_pre_attach_files = self.snapshot_pre_attach_files();
        let outcome = self.with_backends(|registry, host| {
            apply_with_rollback(
                registry,
                host,
                &config_path,
                &state_dir,
                device_id,
                mode,
                &flags,
                attach,
                &eq,
            )
        });
        match outcome {
            Ok(()) => {
                if !attach {
                    self.pre_attach.remove(device_id);
                    self.eq = parse_config(&String::from_utf8_lossy(
                        &fs::read(&self.config_path).unwrap_or_default(),
                    ));
                    self.tray.bypass = !self.eq.enabled;
                }
                self.trace.push(format!(
                    "apply {} {}",
                    device_id,
                    if attach { mode.as_str() } else { "detach" }
                ));
                self.logger.log("fx_apply", json::s(device_id));
                Ok(self.devices_json())
            }
            Err(err) => {
                self.pre_attach = saved_pre_attach;
                let _ = self.restore_pre_attach_files(&saved_pre_attach_files);
                self.eq = parse_config(&String::from_utf8_lossy(
                    &fs::read(&self.config_path).unwrap_or_default(),
                ));
                self.tray.bypass = !self.eq.enabled;
                self.trace.push(format!("apply error {}", err.message()));
                Err(err)
            }
        }
    }

    fn wizard_action(&mut self, action: &str, device_id: Option<&str>) -> Result<Json, AudioError> {
        if action == "start" {
            let id = device_id.ok_or(AudioError::DeviceNotFound)?;
            if id.len() > 256 {
                return Err(AudioError::Other("device id is too long".into()));
            }
            if !self.devices.contains_key(id) {
                return Err(AudioError::DeviceNotFound);
            }
            if self.devices.get(id).map(|d| d.info.flow) != Some(DeviceFlow::Playback) {
                return Err(AudioError::Other(
                    "The Auto Wizard needs a playback device.".into(),
                ));
            }
            WizardSession::ensure_can_start(self.wizard.as_ref())?;
            self.wizard_trial += 1;
        }
        let session = self.wizard.clone();
        let outcome = self.with_wizard(session, |wiz| match action {
            "start" => wiz.start(device_id.unwrap_or("")),
            "confirm_heard" => wiz.confirm_heard(),
            "report_not_heard" => wiz.report_not_heard(),
            "cancel" => wiz.cancel(),
            _ => Err(AudioError::Other("Unknown wizard action.".into())),
        });
        match outcome {
            Ok(session) => {
                if session.phase == WizardPhase::Saved {
                    self.pre_wizard = None;
                    self.trace.push("wizard saved".into());
                } else if session.phase == WizardPhase::Restored {
                    self.trace.push("wizard cancel".into());
                } else if session.phase == WizardPhase::Failed {
                    self.trace.push("wizard exhausted".into());
                } else {
                    self.logger.log(
                        "wizard_step",
                        json::s(ApoMode::wizard_order()[session.mode_index.min(2)].as_str()),
                    );
                }
                self.wizard = Some(session);
                Ok(self.wizard_json())
            }
            Err(err) => {
                self.trace.push(format!("wizard error {}", err.message()));
                Err(err)
            }
        }
    }

    fn interrupt_apply(&mut self, device_id: &str) -> Result<(), AudioError> {
        let snapshot = self.snapshot_device(device_id)?;
        let bytes = fs::read(&self.config_path).unwrap_or_default();
        write_journal(&self.state_dir, device_id, &snapshot, &bytes, true)?;
        self.apply_fx(device_id, ApoMode::SfxEfx, &TroubleshootingFlags::default())?;
        self.trace.push("interrupted".into());
        Ok(())
    }

    fn recover_journal(&mut self) -> Result<(), AudioError> {
        let config_path = self.config_path.clone();
        let state_dir = self.state_dir.clone();
        let owner = self.journal_owner.clone();
        let acl = self.journal_acl.clone();
        let reparse = self.journal_reparse;
        self.with_backends(|registry, host| {
            recover_from_journal(
                registry,
                host,
                &config_path,
                &state_dir,
                &owner,
                &acl,
                reparse,
            )
        })?;
        self.eq = parse_config(&String::from_utf8_lossy(
            &fs::read(&self.config_path).unwrap_or_default(),
        ));
        self.tray.bypass = !self.eq.enabled;
        Ok(())
    }

    fn with_backends<T>(
        &mut self,
        f: impl FnOnce(&mut SimHandle<'_>, &mut SimHandle<'_>) -> T,
    ) -> T {
        let taken = std::mem::replace(self, SimState::blank(self.root.clone()));
        let cell = RefCell::new(taken);
        let mut registry = SimHandle { cell: &cell };
        let mut host = SimHandle { cell: &cell };
        let out = f(&mut registry, &mut host);
        *self = cell.into_inner();
        out
    }

    fn with_wizard<T>(
        &mut self,
        session: Option<WizardSession>,
        f: impl FnOnce(&mut AutoWizard<SimHandle<'_>>) -> T,
    ) -> T {
        let taken = std::mem::replace(self, SimState::blank(self.root.clone()));
        let cell = RefCell::new(taken);
        let mut wiz = AutoWizard::resume(SimHandle { cell: &cell }, session);
        let out = f(&mut wiz);
        let session = wiz.session().cloned();
        *self = cell.into_inner();
        self.wizard = session;
        out
    }

    fn installer_start(&mut self) -> Result<Json, AudioError> {
        if self.faults.contains(&Fault::InstallerFailure) {
            self.installer.stage = "error".into();
            self.installer.error = Some("Equalizer APO setup failed. You can retry or abort.".into());
            self.trace.push("installer failure".into());
            return Ok(self.installer_json());
        }
        if self.installer.present || self.faults.contains(&Fault::InstallerPresent) {
            self.installer.present = true;
            self.installer.stage = "complete".into();
            self.installer.progress = 100;
            self.installer.error = None;
            self.trace.push("installer skip /S".into());
            return Ok(self.installer_json());
        }
        self.installer.present = true;
        self.installer.stage = "complete".into();
        self.installer.progress = 100;
        self.trace.push("installer /S".into());
        self.logger.log("installer", json::s("complete"));
        Ok(self.installer_json())
    }

    fn snapshot_pre_attach_files(&self) -> BTreeMap<String, Vec<u8>> {
        let mut files = BTreeMap::new();
        let Ok(entries) = fs::read_dir(&self.state_dir) else {
            return files;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("pre-attach-") && name.ends_with(".cfg") {
                if let Ok(bytes) = fs::read(entry.path()) {
                    files.insert(name, bytes);
                }
            }
        }
        files
    }

    fn restore_pre_attach_files(&self, saved: &BTreeMap<String, Vec<u8>>) -> Result<(), AudioError> {
        if let Ok(entries) = fs::read_dir(&self.state_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("pre-attach-")
                    && name.ends_with(".cfg")
                    && !saved.contains_key(&name)
                {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        for (name, bytes) in saved {
            fs::write(self.state_dir.join(name), bytes).map_err(|_| AudioError::WriteFailure)?;
        }
        Ok(())
    }

    fn save_world(&self) -> SavedWorld {
        SavedWorld {
            devices: self.devices.clone(),
            eq: self.eq.clone(),
            config_bytes: fs::read(&self.config_path).unwrap_or_default(),
            services_running: self.services_running,
            pre_attach: self.pre_attach.clone(),
            pre_attach_files: self.snapshot_pre_attach_files(),
        }
    }

    fn restore_world(&mut self) -> Result<(), AudioError> {
        let Some(saved) = self.pre_wizard.clone() else {
            return Ok(());
        };
        let config = restore_config_bytes(&self.config_path, &saved.config_bytes);
        let pre_attach_files = self.restore_pre_attach_files(&saved.pre_attach_files);
        self.devices = saved.devices;
        self.eq = saved.eq;
        self.tray.bypass = !self.eq.enabled;
        self.services_running = saved.services_running;
        self.pre_attach = saved.pre_attach;
        config.map_err(|_| AudioError::WriteFailure)?;
        pre_attach_files?;
        self.pre_wizard = None;
        self.trace.push("wizard restore".into());
        Ok(())
    }

    fn restore_snapshot(
        &mut self,
        snapshot: &FxPropertiesSnapshot,
        config_bytes: &[u8],
    ) -> Result<(), AudioError> {
        let _ = ApoRegistryBackend::restore(self, snapshot);
        restore_config_bytes(&self.config_path, config_bytes).map_err(|_| AudioError::WriteFailure)?;
        self.eq = parse_config(&String::from_utf8_lossy(config_bytes));
        self.tray.bypass = !self.eq.enabled;
        Ok(())
    }

    fn snapshot_device(&self, device_id: &str) -> Result<FxPropertiesSnapshot, AudioError> {
        let dev = self
            .devices
            .get(device_id)
            .ok_or(AudioError::DeviceNotFound)?;
        Ok(FxPropertiesSnapshot {
            device_id: device_id.into(),
            values: dev.values.clone(),
            owner: dev.owner.clone(),
            acl: dev.acl.clone(),
            attached: dev.info.attached,
            mode: dev.info.mode,
            flags: dev.info.flags.clone(),
        })
    }

    fn apply_fx(
        &mut self,
        device_id: &str,
        mode: ApoMode,
        flags: &TroubleshootingFlags,
    ) -> Result<(), AudioError> {
        let originals = self
            .pre_attach
            .get(device_id)
            .map(|saved| saved.snapshot.values.clone())
            .or_else(|| original_values_for(device_id, self.fixture).map(|item| item.0));
        let dev = self
            .devices
            .get_mut(device_id)
            .ok_or(AudioError::DeviceNotFound)?;
        if let Some(values) = originals {
            dev.values = values;
        }
        apply_mode_values(&mut dev.values, mode, flags);
        dev.info.attached = true;
        dev.info.mode = mode;
        dev.info.flags = flags.clone();
        Ok(())
    }

    fn detach_fx(&mut self, device_id: &str) -> Result<(), AudioError> {
        if let Some(saved) = self.pre_attach.get(device_id).cloned() {
            self.restore_snapshot(&saved.snapshot, &saved.config_bytes)?;
            if let Some(dev) = self.devices.get_mut(device_id) {
                dev.info.attached = false;
            }
            return Ok(());
        }
        if let Some((values, owner, acl)) = original_values_for(device_id, self.fixture) {
            if let Some(dev) = self.devices.get_mut(device_id) {
                dev.values = values;
                dev.owner = owner;
                dev.acl = acl;
                dev.info.attached = false;
            }
        }
        Ok(())
    }

    fn verify_hook(&self, device_id: &str, attached: bool) -> Result<(), AudioError> {
        match self.devices.get(device_id) {
            Some(dev) if dev.info.attached == attached => Ok(()),
            Some(_) => Err(AudioError::VerificationFailed),
            None => Err(AudioError::EndpointRemoved),
        }
    }

    fn snapshot_json(&self) -> Json {
        let mut obj = Json::obj();
        let map = obj.as_obj_mut().unwrap();
        map.insert("fixture".into(), json::s(self.fixture.as_str()));
        map.insert("devices".into(), self.devices_json());
        map.insert(
            "config_bytes".into(),
            json::s(&String::from_utf8_lossy(
                &fs::read(&self.config_path).unwrap_or_default(),
            )),
        );
        map.insert("registry".into(), self.registry_json());
        let mut services = Json::obj();
        services
            .as_obj_mut()
            .unwrap()
            .insert("Audiosrv".into(), json::b(self.services_running));
        services
            .as_obj_mut()
            .unwrap()
            .insert("AudioEndpointBuilder".into(), json::b(self.services_running));
        map.insert("services".into(), services);
        map.insert("tray".into(), self.tray_json());
        map.insert("installer".into(), self.installer_json());
        map.insert(
            "wizard".into(),
            if self.wizard.is_some() {
                self.wizard_json()
            } else {
                Json::Null
            },
        );
        map.insert(
            "faults".into(),
            Json::Arr(self.faults.iter().map(|f| json::s(f.as_str())).collect()),
        );
        map.insert(
            "trace".into(),
            Json::Arr(self.trace.iter().map(|t| json::s(t)).collect()),
        );
        obj
    }

    fn devices_json(&self) -> Json {
        let devices = self
            .devices
            .values()
            .map(|d| device_to_json(&d.info))
            .collect();
        let mut obj = Json::obj();
        obj.as_obj_mut()
            .unwrap()
            .insert("devices".into(), Json::Arr(devices));
        obj
    }

    fn registry_json(&self) -> Json {
        let mut obj = Json::obj();
        for (id, dev) in &self.devices {
            let mut entry = Json::obj();
            let map = entry.as_obj_mut().unwrap();
            let mut values = Json::obj();
            for (k, v) in &dev.values {
                values.as_obj_mut().unwrap().insert(
                    k.clone(),
                    match v {
                        Some(s) => json::s(s),
                        None => Json::Null,
                    },
                );
            }
            map.insert("values".into(), values);
            map.insert("owner".into(), json::s(&dev.owner));
            map.insert("acl".into(), json::s(&dev.acl));
            obj.as_obj_mut().unwrap().insert(id.clone(), entry);
        }
        obj
    }

    fn tray_json(&self) -> Json {
        let mut obj = Json::obj();
        let map = obj.as_obj_mut().unwrap();
        map.insert("bypass".into(), json::b(self.tray.bypass));
        map.insert(
            "launch_at_startup".into(),
            json::b(self.tray.launch_at_startup),
        );
        map.insert("run_value".into(), json::s(&self.tray.run_value));
        map.insert("session_alive".into(), json::b(self.tray.session_alive));
        obj
    }

    fn installer_json(&self) -> Json {
        let mut obj = Json::obj();
        let map = obj.as_obj_mut().unwrap();
        map.insert("present".into(), json::b(self.installer.present));
        map.insert("stage".into(), json::s(&self.installer.stage));
        map.insert("progress".into(), json::n(self.installer.progress as f64));
        map.insert(
            "error".into(),
            self.installer
                .error
                .as_ref()
                .map(|e| json::s(e))
                .unwrap_or(Json::Null),
        );
        map.insert("launched".into(), json::b(self.installer.launched));
        obj
    }

    fn wizard_json(&self) -> Json {
        let Some(session) = &self.wizard else {
            return Json::Null;
        };
        let mut obj = Json::obj();
        let map = obj.as_obj_mut().unwrap();
        map.insert("device_id".into(), json::s(&session.device_id));
        map.insert(
            "mode".into(),
            json::s(ApoMode::wizard_order()[session.mode_index.min(2)].as_str()),
        );
        map.insert("phase".into(), json::s(session.phase.as_str()));
        map.insert("trial_id".into(), json::n(self.wizard_trial as f64));
        map.insert("restore_pending".into(), json::b(session.restore_pending));
        map.insert(
            "error".into(),
            session
                .error
                .as_ref()
                .map(|e| json::s(e))
                .unwrap_or(Json::Null),
        );
        obj
    }
}

impl ApoRegistryBackend for SimState {
    fn list_devices(&self) -> Vec<AudioDevice> {
        self.devices.values().map(|d| d.info.clone()).collect()
    }

    fn snapshot(&self, device_id: &str) -> Result<FxPropertiesSnapshot, String> {
        self.snapshot_device(device_id).map_err(|e| e.message())
    }

    fn apply(
        &mut self,
        device_id: &str,
        mode: ApoMode,
        flags: &TroubleshootingFlags,
    ) -> Result<(), String> {
        if !self.pre_attach.contains_key(device_id) {
            let snapshot = self.snapshot_device(device_id).map_err(|e| e.message())?;
            let config_bytes = fs::read(&self.config_path).unwrap_or_default();
            self.pre_attach.insert(
                device_id.to_string(),
                SavedAttach {
                    snapshot,
                    config_bytes,
                },
            );
        }
        self.apply_fx(device_id, mode, flags).map_err(|e| e.message())
    }

    fn restore(&mut self, snapshot: &FxPropertiesSnapshot) -> Result<(), String> {
        if !self.devices.contains_key(&snapshot.device_id) {
            if let Some(dev) = self.removed.remove(&snapshot.device_id) {
                self.devices.insert(snapshot.device_id.clone(), dev);
            }
        }
        if let Some(dev) = self.devices.get_mut(&snapshot.device_id) {
            dev.values = snapshot.values.clone();
            dev.owner = snapshot.owner.clone();
            dev.acl = snapshot.acl.clone();
            dev.info.attached = snapshot.attached;
            dev.info.mode = snapshot.mode;
            dev.info.flags = snapshot.flags.clone();
            Ok(())
        } else {
            Err("missing device".into())
        }
    }

    fn verify_hook(&self, device_id: &str, attached: bool) -> Result<(), String> {
        SimState::verify_hook(self, device_id, attached).map_err(|e| e.message())
    }

    fn detach(&mut self, device_id: &str) -> Result<(), String> {
        self.detach_fx(device_id).map_err(|e| e.message())
    }
}

impl AudioHost for SimState {
    fn restart_audio_stack(&mut self, device_id: &str) -> Result<(), AudioError> {
        self.trace.push(format!("restart {device_id}"));
        self.logger.log("scm_restart", json::s(device_id));
        if self.faults.contains(&Fault::ServiceLock) && self.lock_failures_left > 0 {
            self.lock_failures_left -= 1;
            self.lock_attempts += 1;
            self.services_running = false;
            return Err(AudioError::ServiceLocked);
        }
        self.services_running = true;
        if self.faults.contains(&Fault::EndpointRemoved) {
            if let Some(dev) = self.devices.remove(device_id) {
                self.removed.insert(device_id.to_string(), dev);
            }
            return Err(AudioError::EndpointRemoved);
        }
        Ok(())
    }

    fn services_running(&self) -> bool {
        self.services_running
    }

    fn apo_loaded(&self, device_id: &str) -> bool {
        self.devices
            .get(device_id)
            .map(|d| d.info.attached)
            .unwrap_or(false)
    }

    fn device_present(&self, device_id: &str) -> bool {
        self.devices.contains_key(device_id)
    }

    fn uac_allowed(&mut self) -> Result<(), AudioError> {
        if self.faults.contains(&Fault::UacCancel) {
            Err(AudioError::UacCancelled)
        } else {
            Ok(())
        }
    }
}

impl InstallerState {
    fn fresh(present: bool) -> Self {
        Self {
            present,
            stage: if present { "present".into() } else { "idle".into() },
            progress: 0,
            error: None,
            launched: false,
        }
    }
}

fn fresh_tray() -> TrayState {
    TrayState {
        bypass: false,
        launch_at_startup: false,
        run_value: quoted_app_path(),
        session_alive: true,
    }
}

fn default_playback(id: &str, name: &str, is_default: bool) -> DeviceState {
    let mut values = empty_fx();
    values.insert(
        LFX.into(),
        Some("{11111111-1111-1111-1111-111111111111}".into()),
    );
    values.insert(
        GFX.into(),
        Some("{22222222-2222-2222-2222-222222222222}".into()),
    );
    DeviceState {
        info: AudioDevice {
            id: id.into(),
            name: name.into(),
            flow: DeviceFlow::Playback,
            is_default,
            attached: false,
            mode: ApoMode::LfxGfx,
            flags: TroubleshootingFlags::default(),
        },
        values,
        owner: "Administrators".into(),
        acl: "admin-write".into(),
    }
}

fn default_capture(id: &str, name: &str, is_default: bool) -> DeviceState {
    let mut dev = default_playback(id, name, is_default);
    dev.info.flow = DeviceFlow::Capture;
    dev
}

fn apply_prior_ai04(dev: &mut DeviceState) {
    dev.values.insert(
        LFX.into(),
        Some("{AAAAAAAA-AAAA-AAAA-AAAA-AAAAAAAAAAAA}".into()),
    );
    dev.values.insert(
        GFX.into(),
        Some("{BBBBBBBB-BBBB-BBBB-BBBB-BBBBBBBBBBBB}".into()),
    );
    dev.values.insert(
        CHILD_LFX.into(),
        Some(
            "{AAAAAAAA-AAAA-AAAA-AAAA-AAAAAAAAAAAA};{CCCCCCCC-CCCC-CCCC-CCCC-CCCCCCCCCCCC}".into(),
        ),
    );
    dev.values.insert(
        CHILD_GFX.into(),
        Some(
            "{BBBBBBBB-BBBB-BBBB-BBBB-BBBBBBBBBBBB};{DDDDDDDD-DDDD-DDDD-DDDD-DDDDDDDDDDDD}".into(),
        ),
    );
    dev.values.insert(SFX.into(), None);
    dev.values.insert(MFX.into(), None);
    dev.values.insert(EFX.into(), None);
    dev.owner = "TrustedInstaller".into();
    dev.acl = "admin-write".into();
}

fn empty_fx() -> BTreeMap<String, Option<String>> {
    let mut values = BTreeMap::new();
    for key in [LFX, GFX, SFX, MFX, EFX, CHILD_LFX, CHILD_GFX] {
        values.insert(key.into(), None);
    }
    values
}

fn original_values_for(
    device_id: &str,
    fixture: Fixture,
) -> Option<(BTreeMap<String, Option<String>>, String, String)> {
    if fixture == Fixture::Empty {
        return None;
    }
    let mut dev = match device_id {
        "AI-01" => default_playback("AI-01", "Speakers", true),
        "AI-04" => default_playback("AI-04", "Headphones", false),
        "MIC-01" => default_capture("MIC-01", "Microphone", true),
        _ => return None,
    };
    if fixture == Fixture::Prior && device_id == "AI-04" {
        apply_prior_ai04(&mut dev);
    }
    Some((dev.values, dev.owner, dev.acl))
}

fn quoted_app_path() -> String {
    "\"C:\\Program Files\\EqApoModern\\eqapo-modern.exe\"".into()
}

fn unique_stamp() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// Convert EqConfig to the HTTP JSON shape.
pub fn eq_to_json(cfg: &EqConfig, write_ms: u128) -> Json {
    let mut obj = Json::obj();
    let map = obj.as_obj_mut().unwrap();
    map.insert("enabled".into(), json::b(cfg.enabled));
    map.insert("preamp".into(), json::n(cfg.preamp as f64));
    map.insert("mode".into(), json::s(cfg.mode.as_str()));
    map.insert("preset_name".into(), json::s(&cfg.preset_name));
    let bands = cfg
        .bands
        .iter()
        .map(|b| {
            let mut band = Json::obj();
            let m = band.as_obj_mut().unwrap();
            m.insert("freq".into(), json::n(b.freq as f64));
            m.insert("gain".into(), json::n(b.gain as f64));
            m.insert("q".into(), json::n(b.q as f64));
            band
        })
        .collect();
    map.insert("bands".into(), Json::Arr(bands));
    let freqs: Vec<f32> = (0..32)
        .map(|i| 20.0 * (1000.0f32).powf(i as f32 / 31.0))
        .collect();
    let curve = cfg
        .response_curve(&freqs)
        .into_iter()
        .zip(freqs)
        .map(|(g, f)| {
            let mut p = Json::obj();
            let m = p.as_obj_mut().unwrap();
            m.insert("freq".into(), json::n(f as f64));
            m.insert("gain".into(), json::n(g as f64));
            p
        })
        .collect();
    map.insert("curve".into(), Json::Arr(curve));
    map.insert("write_ms".into(), json::n(write_ms as f64));
    obj
}

fn device_to_json(dev: &AudioDevice) -> Json {
    let mut obj = Json::obj();
    let map = obj.as_obj_mut().unwrap();
    map.insert("id".into(), json::s(&dev.id));
    map.insert("name".into(), json::s(&dev.name));
    map.insert("flow".into(), json::s(dev.flow.as_str()));
    map.insert("is_default".into(), json::b(dev.is_default));
    map.insert("attached".into(), json::b(dev.attached));
    map.insert("mode".into(), json::s(dev.mode.as_str()));
    let mut flags = Json::obj();
    let f = flags.as_obj_mut().unwrap();
    f.insert("install_pre_mix".into(), json::b(dev.flags.install_pre_mix));
    f.insert(
        "use_original_pre_mix".into(),
        json::b(dev.flags.use_original_pre_mix),
    );
    f.insert("install_post_mix".into(), json::b(dev.flags.install_post_mix));
    f.insert(
        "use_original_post_mix".into(),
        json::b(dev.flags.use_original_post_mix),
    );
    f.insert(
        "allow_silent_buffer_modification".into(),
        json::b(dev.flags.allow_silent_buffer_modification),
    );
    map.insert("flags".into(), flags);
    obj
}

/// Parse an EQ PUT body into EqConfig. Rejects wrong types and oversize fields.
pub fn eq_from_json(value: &Json) -> Result<EqConfig, String> {
    let obj = value
        .as_obj()
        .ok_or_else(|| "EQ body must be an object".to_string())?;
    let mut cfg = EqConfig::flat_15();
    if let Some(v) = obj.get("enabled") {
        cfg.enabled = v
            .as_bool()
            .ok_or_else(|| "enabled must be a boolean".to_string())?;
    }
    if let Some(v) = obj.get("preamp") {
        cfg.preamp = v
            .as_f64()
            .ok_or_else(|| "preamp must be a number".to_string())? as f32;
    }
    if let Some(v) = obj.get("mode") {
        let mode = v
            .as_str()
            .ok_or_else(|| "mode must be a string".to_string())?;
        cfg.mode = BandMode::parse(mode).ok_or_else(|| "unknown EQ mode".to_string())?;
    }
    if let Some(v) = obj.get("preset_name") {
        let name = v
            .as_str()
            .ok_or_else(|| "preset_name must be a string".to_string())?;
        if name.chars().count() > 64 {
            return Err("preset_name is too long".into());
        }
        if name.chars().any(char::is_control) {
            return Err("preset_name contains a control character".into());
        }
        cfg.preset_name = name.to_string();
    }
    if let Some(v) = obj.get("bands") {
        let arr = v
            .as_arr()
            .ok_or_else(|| "bands must be an array".to_string())?;
        match cfg.mode {
            BandMode::Band15 if arr.len() != BAND15_HZ.len() => {
                return Err("Band15 requires exactly 15 bands".into());
            }
            BandMode::Band31 if arr.len() != BAND31_HZ.len() => {
                return Err("Band31 requires exactly 31 bands".into());
            }
            BandMode::Variable if arr.len() > 64 => return Err("too many variable bands".into()),
            _ => {}
        }
        let mut bands = Vec::new();
        for item in arr {
            let b = item
                .as_obj()
                .ok_or_else(|| "band must be an object".to_string())?;
            let freq = b
                .get("freq")
                .and_then(|x| x.as_f64())
                .ok_or_else(|| "band freq must be a number".to_string())? as f32;
            let gain = b
                .get("gain")
                .and_then(|x| x.as_f64())
                .ok_or_else(|| "band gain must be a number".to_string())? as f32;
            let q = b.get("q").and_then(|x| x.as_f64()).unwrap_or(1.41) as f32;
            bands.push(crate::config::Band::clamped(freq, gain, q));
        }
        cfg.bands = bands;
    } else if cfg.mode == BandMode::Band31 {
        cfg.bands = BAND31_HZ
            .iter()
            .map(|hz| crate::config::Band::clamped(*hz, 0.0, 1.41))
            .collect();
    }
    cfg.clamp();
    Ok(cfg)
}

pub fn flags_from_json(value: Option<&Json>) -> Result<TroubleshootingFlags, String> {
    let mut flags = TroubleshootingFlags::default();
    let Some(value) = value else {
        return Ok(flags);
    };
    let obj = value
        .as_obj()
        .ok_or_else(|| "flags must be an object".to_string())?;
    let read = |key: &str, slot: &mut bool| -> Result<(), String> {
        if let Some(v) = obj.get(key) {
            *slot = v
                .as_bool()
                .ok_or_else(|| format!("{key} must be a boolean"))?;
        }
        Ok(())
    };
    read("install_pre_mix", &mut flags.install_pre_mix)?;
    read("use_original_pre_mix", &mut flags.use_original_pre_mix)?;
    read("install_post_mix", &mut flags.install_post_mix)?;
    read("use_original_post_mix", &mut flags.use_original_post_mix)?;
    read(
        "allow_silent_buffer_modification",
        &mut flags.allow_silent_buffer_modification,
    )?;
    Ok(flags)
}
