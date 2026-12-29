//! APO mode, troubleshooting flags, and FxProperties snapshot/apply/restore.

use std::collections::BTreeMap;

/// Equalizer APO connection mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApoMode {
    LfxGfx,
    SfxMfx,
    SfxEfx,
}

impl ApoMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ApoMode::LfxGfx => "LfxGfx",
            ApoMode::SfxMfx => "SfxMfx",
            ApoMode::SfxEfx => "SfxEfx",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "LfxGfx" | "LFX/GFX" => Some(ApoMode::LfxGfx),
            "SfxMfx" | "SFX/MFX" => Some(ApoMode::SfxMfx),
            "SfxEfx" | "SFX/EFX" => Some(ApoMode::SfxEfx),
            _ => None,
        }
    }

    /// Wizard cycle order: LfxGfx → SfxEfx → SfxMfx.
    pub fn wizard_order() -> [ApoMode; 3] {
        [ApoMode::LfxGfx, ApoMode::SfxEfx, ApoMode::SfxMfx]
    }
}

/// Playback or capture endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceFlow {
    Playback,
    Capture,
}

impl DeviceFlow {
    pub fn as_str(self) -> &'static str {
        match self {
            DeviceFlow::Playback => "Playback",
            DeviceFlow::Capture => "Capture",
        }
    }
}

/// Five troubleshooting toggles from the legacy Configurator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TroubleshootingFlags {
    pub install_pre_mix: bool,
    pub use_original_pre_mix: bool,
    pub install_post_mix: bool,
    pub use_original_post_mix: bool,
    pub allow_silent_buffer_modification: bool,
}

impl Default for TroubleshootingFlags {
    fn default() -> Self {
        Self {
            install_pre_mix: true,
            use_original_pre_mix: true,
            install_post_mix: true,
            use_original_post_mix: true,
            allow_silent_buffer_modification: false,
        }
    }
}

/// One audio endpoint as listed by the backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
    pub flow: DeviceFlow,
    pub is_default: bool,
    pub attached: bool,
    pub mode: ApoMode,
    pub flags: TroubleshootingFlags,
}

/// Exact FxProperties snapshot, including absent keys, owner, and ACL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FxPropertiesSnapshot {
    pub device_id: String,
    pub values: BTreeMap<String, Option<String>>,
    pub owner: String,
    pub acl: String,
    pub attached: bool,
    pub mode: ApoMode,
    pub flags: TroubleshootingFlags,
}

/// Registry access used by apply, detach, wizard, and rollback.
pub trait ApoRegistryBackend {
    fn list_devices(&self) -> Vec<AudioDevice>;
    fn snapshot(&self, device_id: &str) -> Result<FxPropertiesSnapshot, String>;
    fn apply(
        &mut self,
        device_id: &str,
        mode: ApoMode,
        flags: &TroubleshootingFlags,
    ) -> Result<(), String>;
    fn restore(&mut self, snapshot: &FxPropertiesSnapshot) -> Result<(), String>;
    fn verify_hook(&self, device_id: &str, attached: bool) -> Result<(), String>;
    fn detach(&mut self, device_id: &str) -> Result<(), String>;
}

/// Known FxProperties value names.
pub const LFX: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},1";
pub const GFX: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},2";
pub const SFX: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},5";
pub const MFX: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},6";
pub const EFX: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},7";
pub const CHILD_LFX: &str = "{d3993a3f-99c2-4402-b5ec-a92a0367664b},1";
pub const CHILD_GFX: &str = "{d3993a3f-99c2-4402-b5ec-a92a0367664b},2";
pub const PREMIX_CLSID: &str = "{EACD2258-FCAC-4FF4-B36D-419E924A6D79}";
pub const POSTMIX_CLSID: &str = "{EC1CC9CE-FAED-4822-828A-82A81A6F018F}";

/// Admin-only state directory used on Windows; the simulator maps this under temp.
pub const STATE_DIR_WINDOWS: &str = r"%PROGRAMDATA%\EqApoModern\state";

/// True when restore storage is safe for a privileged write.
pub fn restore_storage_allowed(owner: &str, acl: &str, reparse: bool) -> bool {
    !reparse && is_admin_owner(owner) && is_admin_acl(acl)
}

pub fn is_admin_owner(owner: &str) -> bool {
    matches!(
        owner,
        "TrustedInstaller" | "Administrators" | "SYSTEM" | "admin"
    )
}

pub fn is_admin_acl(acl: &str) -> bool {
    acl.contains("admin-write") || acl.contains("Administrators")
}

/// Apply wrapper CLSIDs for a mode while keeping original child chains.
pub fn apply_mode_values(
    values: &mut BTreeMap<String, Option<String>>,
    mode: ApoMode,
    flags: &TroubleshootingFlags,
) {
    let pre = if flags.install_pre_mix {
        Some(PREMIX_CLSID.to_string())
    } else {
        values.get(pre_slot(mode)).cloned().flatten()
    };
    let post = if flags.install_post_mix {
        Some(POSTMIX_CLSID.to_string())
    } else {
        values.get(post_slot(mode)).cloned().flatten()
    };
    match mode {
        ApoMode::LfxGfx => {
            values.insert(LFX.into(), pre);
            values.insert(GFX.into(), post);
        }
        ApoMode::SfxMfx => {
            values.insert(SFX.into(), pre);
            values.insert(MFX.into(), post);
        }
        ApoMode::SfxEfx => {
            values.insert(SFX.into(), pre);
            values.insert(EFX.into(), post);
        }
    }
}

fn pre_slot(mode: ApoMode) -> &'static str {
    match mode {
        ApoMode::LfxGfx => LFX,
        ApoMode::SfxMfx | ApoMode::SfxEfx => SFX,
    }
}

fn post_slot(mode: ApoMode) -> &'static str {
    match mode {
        ApoMode::LfxGfx => GFX,
        ApoMode::SfxMfx => MFX,
        ApoMode::SfxEfx => EFX,
    }
}
