//! Audiosrv / AudioEndpointBuilder restart with retries and rollback.

use crate::config::{restore_config_bytes, EqConfig};
use crate::registry::{ApoMode, ApoRegistryBackend, FxPropertiesSnapshot, TroubleshootingFlags};
use std::fs;
use std::path::{Path, PathBuf};

/// Typed restart and apply failures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AudioError {
    UacCancelled,
    ServiceLocked,
    VerificationFailed,
    EndpointRemoved,
    WriteFailure,
    JournalRejected,
    DeviceNotFound,
    Other(String),
}

impl AudioError {
    pub fn message(&self) -> String {
        match self {
            AudioError::UacCancelled => {
                "Windows asked for permission and the request was cancelled. Settings were left unchanged.".into()
            }
            AudioError::ServiceLocked => {
                "Windows Audio stayed locked after 3 retries. Previous settings were restored.".into()
            }
            AudioError::VerificationFailed => {
                "Audio restarted but the equalizer hook did not match the expected state. Previous settings were restored.".into()
            }
            AudioError::EndpointRemoved => {
                "The selected playback device was removed. Previous settings were restored.".into()
            }
            AudioError::WriteFailure => {
                "The equalizer file could not be replaced. The previous file was kept.".into()
            }
            AudioError::JournalRejected => {
                "Recovery data was not trusted, so no registry or config writes were made.".into()
            }
            AudioError::DeviceNotFound => "That audio device is not available.".into(),
            AudioError::Other(msg) => msg.clone(),
        }
    }
}

/// Host operations for SCM restart and APO reload checks.
pub trait AudioHost {
    fn restart_audio_stack(&mut self, device_id: &str) -> Result<(), AudioError>;
    fn services_running(&self) -> bool;
    fn apo_loaded(&self, device_id: &str) -> bool;
    fn device_present(&self, device_id: &str) -> bool;
    fn uac_allowed(&mut self) -> Result<(), AudioError>;
}

/// Restarts Windows Audio without a reboot.
pub struct AudioServiceRestarter;

impl AudioServiceRestarter {
    /// Restart Audiosrv and AudioEndpointBuilder, retrying locks up to 3 times.
    pub fn restart_audio_stack<H: AudioHost>(
        host: &mut H,
        device_id: &str,
    ) -> Result<(), AudioError> {
        host.uac_allowed()?;
        if !host.device_present(device_id) {
            return Err(AudioError::EndpointRemoved);
        }
        let mut last = AudioError::ServiceLocked;
        for _ in 0..3 {
            match host.restart_audio_stack(device_id) {
                Ok(()) => {
                    if !host.device_present(device_id) {
                        return Err(AudioError::EndpointRemoved);
                    }
                    return Ok(());
                }
                Err(AudioError::ServiceLocked) => last = AudioError::ServiceLocked,
                Err(other) => return Err(other),
            }
        }
        Err(last)
    }
}

/// Journal of a pending apply, stored only in the admin state directory.
#[derive(Clone, Debug)]
pub struct ApplyJournal {
    pub device_id: String,
    pub snapshot: FxPropertiesSnapshot,
    pub config_bytes: Vec<u8>,
    pub expect_attached: bool,
}

/// Snapshot, mutate, restart, verify; restore FxProperties and config on failure.
pub fn apply_with_rollback<R, H>(
    registry: &mut R,
    host: &mut H,
    config_path: &Path,
    state_dir: &Path,
    device_id: &str,
    mode: ApoMode,
    flags: &TroubleshootingFlags,
    attach: bool,
    config: &EqConfig,
) -> Result<(), AudioError>
where
    R: ApoRegistryBackend,
    H: AudioHost,
{
    host.uac_allowed()?;
    if !host.device_present(device_id) {
        return Err(AudioError::DeviceNotFound);
    }
    let snapshot = registry
        .snapshot(device_id)
        .map_err(|_| AudioError::DeviceNotFound)?;
    let config_bytes = fs::read(config_path).unwrap_or_default();
    write_journal(state_dir, device_id, &snapshot, &config_bytes, attach)?;
    let result = (|| {
        if attach {
            registry
                .apply(device_id, mode, flags)
                .map_err(AudioError::Other)?;
            crate::config::atomic_write_config(config_path, config, state_dir)
                .map_err(|_| AudioError::WriteFailure)?;
        } else {
            registry.detach(device_id).map_err(AudioError::Other)?;
            restore_config_bytes(config_path, &snapshot_config_or_current(state_dir, &config_bytes))
                .map_err(|_| AudioError::WriteFailure)?;
        }
        AudioServiceRestarter::restart_audio_stack(host, device_id)?;
        registry
            .verify_hook(device_id, attach)
            .map_err(|_| AudioError::VerificationFailed)?;
        if attach && !host.apo_loaded(device_id) {
            return Err(AudioError::VerificationFailed);
        }
        Ok(())
    })();
    match result {
        Ok(()) => {
            let _ = fs::remove_file(journal_path(state_dir));
            Ok(())
        }
        Err(err) => {
            recover(registry, host, config_path, state_dir, &snapshot, &config_bytes)?;
            Err(err)
        }
    }
}

fn snapshot_config_or_current(state_dir: &Path, current: &[u8]) -> Vec<u8> {
    fs::read(state_dir.join("pre-attach-config.txt")).unwrap_or_else(|_| current.to_vec())
}

/// Recover from a journal. Tampered or user-writable journals cause zero writes.
pub fn recover_from_journal<R, H>(
    registry: &mut R,
    host: &mut H,
    config_path: &Path,
    state_dir: &Path,
    journal_owner: &str,
    journal_acl: &str,
    reparse: bool,
) -> Result<(), AudioError>
where
    R: ApoRegistryBackend,
    H: AudioHost,
{
    if !crate::registry::restore_storage_allowed(journal_owner, journal_acl, reparse) {
        return Err(AudioError::JournalRejected);
    }
    let path = journal_path(state_dir);
    if !path.exists() {
        return Ok(());
    }
    let text = fs::read_to_string(&path).map_err(|e| AudioError::Other(e.to_string()))?;
    let journal = parse_journal(&text).ok_or(AudioError::JournalRejected)?;
    recover(
        registry,
        host,
        config_path,
        state_dir,
        &journal.snapshot,
        &journal.config_bytes,
    )
}

fn recover<R, H>(
    registry: &mut R,
    host: &mut H,
    config_path: &Path,
    state_dir: &Path,
    snapshot: &FxPropertiesSnapshot,
    config_bytes: &[u8],
) -> Result<(), AudioError>
where
    R: ApoRegistryBackend,
    H: AudioHost,
{
    registry
        .restore(snapshot)
        .map_err(AudioError::Other)?;
    restore_config_bytes(config_path, config_bytes).map_err(|_| AudioError::WriteFailure)?;
    let _ = host.restart_audio_stack(&snapshot.device_id);
    let read_cfg = fs::read(config_path).unwrap_or_default();
    let read_snap = registry.snapshot(&snapshot.device_id).ok();
    if read_cfg != config_bytes || read_snap.as_ref() != Some(snapshot) {
        return Err(AudioError::Other(
            "Recovery was incomplete; the journal was kept.".into(),
        ));
    }
    if !host.services_running() {
        return Err(AudioError::Other(
            "Recovery restored settings but audio services are not running; the journal was kept."
                .into(),
        ));
    }
    let _ = fs::remove_file(journal_path(state_dir));
    Ok(())
}

fn journal_path(state_dir: &Path) -> PathBuf {
    state_dir.join("apply.journal")
}

fn write_journal(
    state_dir: &Path,
    device_id: &str,
    snapshot: &FxPropertiesSnapshot,
    config_bytes: &[u8],
    expect_attached: bool,
) -> Result<(), AudioError> {
    fs::create_dir_all(state_dir).map_err(|e| AudioError::Other(e.to_string()))?;
    let mut body = format!(
        "device={}\nowner={}\nacl={}\nattached={}\nmode={}\nexpect={}\n",
        device_id,
        snapshot.owner,
        snapshot.acl,
        snapshot.attached,
        snapshot.mode.as_str(),
        expect_attached
    );
    for (k, v) in &snapshot.values {
        body.push_str(&format!(
            "val {}={}\n",
            k,
            v.clone().unwrap_or_else(|| "<absent>".into())
        ));
    }
    body.push_str("config<<\n");
    body.push_str(&String::from_utf8_lossy(config_bytes));
    body.push_str("\n>>\n");
    fs::write(journal_path(state_dir), body).map_err(|e| AudioError::Other(e.to_string()))
}

fn parse_journal(text: &str) -> Option<ApplyJournal> {
    let mut device_id = String::new();
    let mut owner = String::new();
    let mut acl = String::new();
    let mut attached = false;
    let mut mode = ApoMode::LfxGfx;
    let mut expect_attached = false;
    let mut values = std::collections::BTreeMap::new();
    let mut flags = TroubleshootingFlags::default();
    let mut in_config = false;
    let mut config = String::new();
    for line in text.lines() {
        if in_config {
            if line == ">>" {
                in_config = false;
            } else {
                if !config.is_empty() {
                    config.push('\n');
                }
                config.push_str(line);
            }
            continue;
        }
        if line == "config<<" {
            in_config = true;
            continue;
        }
        if let Some(v) = line.strip_prefix("device=") {
            device_id = v.into();
        } else if let Some(v) = line.strip_prefix("owner=") {
            owner = v.into();
        } else if let Some(v) = line.strip_prefix("acl=") {
            acl = v.into();
        } else if let Some(v) = line.strip_prefix("attached=") {
            attached = v == "true";
        } else if let Some(v) = line.strip_prefix("mode=") {
            mode = ApoMode::parse(v).unwrap_or(ApoMode::LfxGfx);
        } else if let Some(v) = line.strip_prefix("expect=") {
            expect_attached = v == "true";
        } else if let Some(v) = line.strip_prefix("val ") {
            if let Some((k, val)) = v.split_once('=') {
                values.insert(
                    k.to_string(),
                    if val == "<absent>" {
                        None
                    } else {
                        Some(val.to_string())
                    },
                );
            }
        }
        let _ = &mut flags;
    }
    if device_id.is_empty() {
        return None;
    }
    Some(ApplyJournal {
        device_id: device_id.clone(),
        snapshot: FxPropertiesSnapshot {
            device_id,
            values,
            owner,
            acl,
            attached,
            mode,
            flags,
        },
        config_bytes: config.into_bytes(),
        expect_attached,
    })
}
