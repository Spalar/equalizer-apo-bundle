//! Auto Wizard: cycle APO modes on a pinned playback endpoint with A/B playback.

use crate::audio_service::AudioError;
use crate::registry::ApoMode;

/// Live wizard session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WizardSession {
    pub device_id: String,
    pub mode_index: usize,
    pub phase: WizardPhase,
    pub error: Option<String>,
}

/// A/B playback and completion states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WizardPhase {
    Idle,
    Bypass,
    Eq,
    Saved,
    Restored,
    Failed,
}

impl WizardPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            WizardPhase::Idle => "idle",
            WizardPhase::Bypass => "bypass",
            WizardPhase::Eq => "eq",
            WizardPhase::Saved => "saved",
            WizardPhase::Restored => "restored",
            WizardPhase::Failed => "failed",
        }
    }
}

/// Host hooks the wizard needs after pinning a device.
pub trait WizardHost {
    fn snapshot_pre_wizard(&mut self, device_id: &str) -> Result<(), AudioError>;
    fn apply_mode(&mut self, device_id: &str, mode: ApoMode) -> Result<(), AudioError>;
    fn play_ab(&mut self, device_id: &str, eq_on: bool) -> Result<(), AudioError>;
    fn restore_pre_wizard(&mut self) -> Result<(), AudioError>;
    fn device_present(&self, device_id: &str) -> bool;
    fn force_all_modes_fail(&self) -> bool;
}

/// Cycles LfxGfx → SfxEfx → SfxMfx on one playback ID.
pub struct AutoWizard<H: WizardHost> {
    host: H,
    session: Option<WizardSession>,
}

impl<H: WizardHost> AutoWizard<H> {
    pub fn new(host: H) -> Self {
        Self {
            host,
            session: None,
        }
    }

    /// Continue a session that was stored between requests.
    pub fn resume(host: H, session: Option<WizardSession>) -> Self {
        Self { host, session }
    }

    pub fn session(&self) -> Option<&WizardSession> {
        self.session.as_ref()
    }

    pub fn host(&self) -> &H {
        &self.host
    }

    pub fn host_mut(&mut self) -> &mut H {
        &mut self.host
    }

    /// Pin `device_id` and start the first mode. Never falls back to the default device.
    pub fn start(&mut self, device_id: &str) -> Result<WizardSession, AudioError> {
        if !self.host.device_present(device_id) {
            return Err(AudioError::EndpointRemoved);
        }
        self.host.snapshot_pre_wizard(device_id)?;
        let session = WizardSession {
            device_id: device_id.to_string(),
            mode_index: 0,
            phase: WizardPhase::Bypass,
            error: None,
        };
        self.session = Some(session);
        self.enter_current_mode()?;
        Ok(self.session.clone().unwrap())
    }

    /// User heard the EQ on the pinned device; keep this mode.
    pub fn confirm_heard(&mut self) -> Result<WizardSession, AudioError> {
        self.ensure_live()?;
        if self.host.force_all_modes_fail() {
            return self.report_not_heard();
        }
        if let Some(session) = self.session.as_mut() {
            session.phase = WizardPhase::Saved;
        }
        Ok(self.session.clone().unwrap())
    }

    /// User did not hear a difference; try the next mode or restore.
    pub fn report_not_heard(&mut self) -> Result<WizardSession, AudioError> {
        self.ensure_live()?;
        let next = self.session.as_ref().unwrap().mode_index + 1;
        if next >= ApoMode::wizard_order().len() {
            self.host.restore_pre_wizard()?;
            if let Some(session) = self.session.as_mut() {
                session.phase = WizardPhase::Failed;
                session.error = Some(
                    "None of the equalizer modes produced a difference. Previous settings were restored."
                        .into(),
                );
            }
            return Ok(self.session.clone().unwrap());
        }
        if let Some(session) = self.session.as_mut() {
            session.mode_index = next;
        }
        self.enter_current_mode()?;
        Ok(self.session.clone().unwrap())
    }

    /// Cancel restores the pre-wizard snapshot.
    pub fn cancel(&mut self) -> Result<WizardSession, AudioError> {
        if self.session.is_none() {
            return Err(AudioError::Other("The Auto Wizard is not running.".into()));
        }
        self.host.restore_pre_wizard()?;
        if let Some(session) = self.session.as_mut() {
            session.phase = WizardPhase::Restored;
            session.error = None;
        }
        Ok(self.session.clone().unwrap())
    }

    fn enter_current_mode(&mut self) -> Result<(), AudioError> {
        let (device_id, mode) = {
            let session = self.session.as_ref().unwrap();
            (
                session.device_id.clone(),
                ApoMode::wizard_order()[session.mode_index],
            )
        };
        if !self.host.device_present(&device_id) {
            return self.fail_and_restore(AudioError::EndpointRemoved);
        }
        if let Err(err) = self.host.apply_mode(&device_id, mode) {
            return self.fail_and_restore(err);
        }
        if !self.host.device_present(&device_id) {
            return self.fail_and_restore(AudioError::EndpointRemoved);
        }
        if let Err(err) = self.host.play_ab(&device_id, false) {
            return self.fail_and_restore(err);
        }
        if let Err(err) = self.host.play_ab(&device_id, true) {
            return self.fail_and_restore(err);
        }
        if let Some(session) = self.session.as_mut() {
            session.phase = WizardPhase::Eq;
        }
        Ok(())
    }

    /// Restore the pre-wizard snapshot, mark the session Failed, and keep `err`.
    fn fail_and_restore(&mut self, err: AudioError) -> Result<(), AudioError> {
        let _ = self.host.restore_pre_wizard();
        if let Some(session) = self.session.as_mut() {
            session.phase = WizardPhase::Failed;
            session.error = Some(err.message());
        }
        Err(err)
    }

    fn ensure_live(&self) -> Result<(), AudioError> {
        match &self.session {
            Some(session)
                if matches!(
                    session.phase,
                    WizardPhase::Bypass | WizardPhase::Eq | WizardPhase::Idle
                ) =>
            {
                Ok(())
            }
            Some(_) => Err(AudioError::Other("The Auto Wizard is not waiting for an answer.".into())),
            None => Err(AudioError::Other("The Auto Wizard is not running.".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::ApoMode;

    struct Host {
        present: bool,
        restored: bool,
        modes: Vec<ApoMode>,
        fail_all: bool,
        fail_apply: Option<AudioError>,
        fail_play: Option<AudioError>,
        fail_restore: bool,
    }

    impl Host {
        fn ready() -> Self {
            Self {
                present: true,
                restored: false,
                modes: Vec::new(),
                fail_all: false,
                fail_apply: None,
                fail_play: None,
                fail_restore: false,
            }
        }
    }

    impl WizardHost for Host {
        fn snapshot_pre_wizard(&mut self, _device_id: &str) -> Result<(), AudioError> {
            Ok(())
        }
        fn apply_mode(&mut self, _device_id: &str, mode: ApoMode) -> Result<(), AudioError> {
            if let Some(err) = self.fail_apply.clone() {
                return Err(err);
            }
            self.modes.push(mode);
            Ok(())
        }
        fn play_ab(&mut self, _device_id: &str, _eq_on: bool) -> Result<(), AudioError> {
            if let Some(err) = self.fail_play.clone() {
                return Err(err);
            }
            Ok(())
        }
        fn restore_pre_wizard(&mut self) -> Result<(), AudioError> {
            if self.fail_restore {
                return Err(AudioError::Other("pending inner transaction".into()));
            }
            self.restored = true;
            Ok(())
        }
        fn device_present(&self, _device_id: &str) -> bool {
            self.present
        }
        fn force_all_modes_fail(&self) -> bool {
            self.fail_all
        }
    }

    fn assert_failed(wiz: &AutoWizard<Host>, err: &AudioError) {
        let session = wiz.session().unwrap();
        assert_eq!(session.phase, WizardPhase::Failed);
        assert_eq!(session.error.as_deref(), Some(err.message().as_str()));
        assert!(!matches!(
            session.phase,
            WizardPhase::Bypass | WizardPhase::Eq
        ));
    }

    #[test]
    fn auto_wizard_cycles_and_cancel_restores() {
        let mut wiz = AutoWizard::new(Host::ready());
        wiz.start("AI-01").unwrap();
        assert_eq!(wiz.host().modes, vec![ApoMode::LfxGfx]);
        wiz.report_not_heard().unwrap();
        assert_eq!(wiz.host().modes, vec![ApoMode::LfxGfx, ApoMode::SfxEfx]);
        wiz.cancel().unwrap();
        assert!(wiz.host().restored);
        assert_eq!(wiz.session().unwrap().phase, WizardPhase::Restored);
    }

    #[test]
    fn start_apply_mode_error_restores_and_marks_failed() {
        let mut host = Host::ready();
        host.fail_apply = Some(AudioError::UacCancelled);
        let mut wiz = AutoWizard::new(host);
        let err = wiz.start("AI-01").unwrap_err();
        assert_eq!(err, AudioError::UacCancelled);
        assert!(wiz.host().restored);
        assert_failed(&wiz, &err);
    }

    #[test]
    fn start_play_ab_error_restores_and_marks_failed() {
        let mut host = Host::ready();
        host.fail_play = Some(AudioError::Other("playback failed".into()));
        let mut wiz = AutoWizard::new(host);
        let err = wiz.start("AI-01").unwrap_err();
        assert_eq!(err, AudioError::Other("playback failed".into()));
        assert!(wiz.host().restored);
        assert_failed(&wiz, &err);
    }

    #[test]
    fn report_not_heard_apply_mode_error_restores_and_marks_failed() {
        let mut wiz = AutoWizard::new(Host::ready());
        wiz.start("AI-01").unwrap();
        wiz.host_mut().fail_apply = Some(AudioError::ServiceLocked);
        let err = wiz.report_not_heard().unwrap_err();
        assert_eq!(err, AudioError::ServiceLocked);
        assert!(wiz.host().restored);
        assert_failed(&wiz, &err);
    }

    #[test]
    fn restore_error_still_marks_failed_with_original_error() {
        let mut host = Host::ready();
        host.fail_apply = Some(AudioError::WriteFailure);
        host.fail_restore = true;
        let mut wiz = AutoWizard::new(host);
        let err = wiz.start("AI-01").unwrap_err();
        assert_eq!(err, AudioError::WriteFailure);
        assert!(!wiz.host().restored);
        assert_failed(&wiz, &err);
    }
}
