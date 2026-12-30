//! Bounded SCM transitions. The shared restarter owns the retry count.
use crate::{ wide, registry_win::ReloadProbe, wasapi_win };
use eqapo_core::{ audio_service::AudioHost, TroubleshootingFlags, AudioError };
use std::{ ptr::null, time::{ Instant, Duration } };
#[link(name = "advapi32")]
extern "system" {
    fn OpenSCManagerW(machine: *const u16, db: *const u16, access: u32) -> usize;
    fn OpenServiceW(manager: usize, name: *const u16, access: u32) -> usize;
    fn CloseServiceHandle(handle: usize) -> i32;
    fn QueryServiceStatus(handle: usize, status: *mut u32) -> i32;
    fn ControlService(handle: usize, control: u32, status: *mut u32) -> i32;
    fn StartServiceW(handle: usize, n: u32, args: *const *const u16) -> i32;
}
struct Handle(usize);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            CloseServiceHandle(self.0);
        }
    }
}

impl Handle {
    fn new(h: usize) -> Result<Self, AudioError> {
        if h == 0 { Err(AudioError::ServiceLocked) } else { Ok(Self(h)) }
    }

    fn state(&self) -> Result<u32, AudioError> {
        let mut status = [0; 7];
        if (unsafe { QueryServiceStatus(self.0, status.as_mut_ptr()) }) == 0 {
            return Err(AudioError::ServiceLocked);
        }
        Ok(status[1])
    }

    fn transition(&self, wanted: u32, deadline: Instant) -> Result<(), AudioError> {
        loop {
            let state = self.state()?;
            if state == wanted {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(AudioError::ServiceLocked);
            }
            let ok = unsafe {
                match state {
                    1 => StartServiceW(self.0, 0, null()),
                    4 => ControlService(self.0, 1, [0; 7].as_mut_ptr()),
                    _ => 1,
                }
            };
            std::thread::sleep(Duration::from_millis(80));
            if ok == 0 && self.state()? != wanted {
                return Err(AudioError::ServiceLocked);
            }
        }
    }
}

pub struct Services {
    audio: Handle,
    builder: Handle,
    pub verify: Option<TroubleshootingFlags>,
    loaded: Option<String>,
}

impl Services {
    pub fn open() -> Result<Self, AudioError> {
        unsafe {
            let manager = Handle::new(OpenSCManagerW(null(), null(), 1))?;
            let open = |s| Handle::new(OpenServiceW(manager.0, wide(s).as_ptr(), 0x34));
            Ok(Self { audio: open("Audiosrv")?, builder: open("AudioEndpointBuilder")?, verify: None, loaded: None })
        }
    }
}

impl AudioHost for Services {
    fn restart_audio_stack(&mut self, id: &str) -> Result<(), AudioError> {
        let end = Instant::now() + Duration::from_secs(3);
        let stopped = self.audio.transition(1, end).and_then(|_| self.builder.transition(1, end));
        self.loaded = None;
        let probe = if stopped.is_ok() && self.verify.is_some() {
            Some(ReloadProbe::start(id))
        } else { None };
        // Even a partial stop must leave both services started.
        let restart = end.max(Instant::now() + Duration::from_millis(500));
        self.builder.transition(4, restart)?;
        self.audio.transition(4, restart)?;
        stopped?;
        if let Some(probe) = probe {
            let flags = self.verify.take().unwrap();
            let probe = probe.map_err(|_| AudioError::VerificationFailed)?;
            if wasapi_win::probe(id).is_ok() && probe.finish(&flags) {
                self.loaded = Some(id.to_owned());
            }
        }
        Ok(())
    }

    fn services_running(&self) -> bool {
        self.audio.state() == Ok(4) && self.builder.state() == Ok(4)
    }

    fn apo_loaded(&self, id: &str) -> bool {
        self.services_running() && self.loaded.as_deref() == Some(id)
    }

    fn device_present(&self, id: &str) -> bool {
        wasapi_win::present(id)
    }

    fn uac_allowed(&mut self) -> Result<(), AudioError> {
        Ok(())
    }
}
