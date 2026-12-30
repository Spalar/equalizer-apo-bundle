//! The bootstrap owns this state machine. Only the setup worker installs files.
pub const NOTICE: &str =
    "Equalizer APO 1.4.2 by Jonas Thedering, GPL-2.0, distributed unmodified. https://sourceforge.net/projects/equalizerapo/";
pub type Digest = [u8; 32];
#[derive(Clone, Copy, Debug)]
pub enum Payload {
    Apo,
    App,
    Helper,
    Setup,
}
use Payload::*;
pub const FILES: [&str; 4] = [
    "EqualizerAPO-x64-1.4.2.exe",
    "eqapo-modern.exe",
    "eqapo-elevated-helper.exe",
    "eqapo-setup.exe",
];
pub trait Worker {
    fn cancelled(&self) -> bool {
        false
    }

    fn present(&self) -> Result<bool, String>;
    fn digest(&self, p: Payload) -> Result<Digest, String>;
    fn setup(&mut self, skip_apo: bool) -> Result<i32, String>;
    fn launch(&mut self) -> Result<(), String>;
}
#[derive(Clone, Debug)]
pub struct Status {
    pub sequence: u64,
    pub stage: &'static str,
    pub progress: u8,
    pub present: bool,
    pub exit_code: Option<i32>,
    pub error: Option<String>,
    pub launched: bool,
}

impl Default for Status {
    fn default() -> Self {
        Self {
            sequence: 0,
            stage: "ready",
            progress: 0,
            present: false,
            exit_code: None,
            error: None,
            launched: false,
        }
    }
}

pub struct BundleInstallPlan {
    pins: [Digest; 4],
    pub status: Status,
}

impl BundleInstallPlan {
    pub fn new(pins: [Digest; 4]) -> Self {
        Self { pins, status: Status::default() }
    }

    fn stage(&mut self, name: &'static str, progress: u8) {
        self.status.sequence += 1;
        self.status.stage = name;
        self.status.progress = progress;
    }

    pub fn abort(&mut self) {
        self.stage("aborted", self.status.progress)
    }

    pub fn reset(&mut self) {
        if !self.status.launched {
            self.status = Status { sequence: self.status.sequence + 1, ..Status::default() };
        }
    }

    pub fn start(
        &mut self,
        w: &mut impl Worker,
        mut report: impl FnMut(&Status)
    ) -> Result<(), String> {
        if self.status.stage != "ready" {
            return Err("Reset before retrying".into());
        }
        self.stage("verifying", 5);
        report(&self.status);
        let result: Result<(), String> = (|| {
            self.status.present = w.present()?;
            for p in [Setup, Apo, App, Helper] {
                if w.cancelled() {
                    return Err("Setup aborted".into());
                }
                let pin = self.pins[p as usize];
                if pin == [0; 32] || w.digest(p)? != pin {
                    return Err(format!("Invalid SHA-256 for {}", FILES[p as usize]));
                }
            }
            self.stage(if self.status.present { "installing_app" } else { "installing_apo" }, 35);
            report(&self.status);
            if w.cancelled() {
                return Err("Setup aborted".into());
            }
            let code = w.setup(self.status.present)?;
            self.status.exit_code = Some(code);
            if w.cancelled() {
                return Err("Setup aborted".into());
            }
            if code != 0 {
                return Err(format!("Setup exited with code {code}"));
            }
            self.status.present = true;
            self.stage("complete", 100);
            Ok(())
        })();
        if let Err(e) = &result {
            self.status.error = Some(e.clone());
            self.stage(if w.cancelled() { "aborted" } else { "error" }, self.status.progress);
        }
        report(&self.status);
        result
    }

    pub fn launch(&mut self, w: &mut impl Worker) -> Result<(), String> {
        if self.status.stage != "complete" || self.status.launched {
            return Err("Launch unavailable".into());
        }
        w.launch()?;
        self.status.launched = true;
        self.status.sequence += 1;
        Ok(())
    }
}

#[cfg(windows)]
pub use native::*;
#[cfg(windows)]
mod native {
    use super::*;
    use crate::{ last, wide, registry_win::{ apo_present, program_files, check_path } };
    use std::{
        fs::{ self, File },
        path::{ Path, PathBuf },
        os::windows::fs::OpenOptionsExt,
        ptr::null_mut,
    };

    #[link(name = "bcrypt")]
    extern "system" {
        fn BCryptOpenAlgorithmProvider(
            out: *mut usize,
            name: *const u16,
            provider: *const u16,
            flags: u32
        ) -> i32;
        fn BCryptHash(
            alg: usize,
            key: *const u8,
            key_len: u32,
            data: *const u8,
            len: u32,
            out: *mut u8,
            size: u32
        ) -> i32;
        fn BCryptCloseAlgorithmProvider(alg: usize, flags: u32) -> i32;
    }

    pub fn sha256(data: &[u8]) -> Result<Digest, String> {
        let len = data
            .len()
            .try_into()
            .map_err(|_| "Payload too large")?;
        let mut alg = 0;
        let mut out = [0; 32];
        unsafe {
            if BCryptOpenAlgorithmProvider(&mut alg, wide("SHA256").as_ptr(), null_mut(), 0) != 0 {
                return Err("SHA-256 unavailable".into());
            }
            let code = BCryptHash(alg, null_mut(), 0, data.as_ptr(), len, out.as_mut_ptr(), 32);
            BCryptCloseAlgorithmProvider(alg, 0);
            if code != 0 {
                return Err("SHA-256 failed".into());
            }
        }
        Ok(out)
    }

    pub fn pin(s: Option<&str>) -> Result<Digest, String> {
        let s = s.ok_or("Missing build pin")?;
        if s.len() != 64 || !s.is_ascii() {
            return Err("Invalid build pin".into());
        }
        let mut bytes = [0; 32];
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).map_err(|_| "Invalid build pin")?;
        }
        if bytes == [0; 32] {
            return Err("Empty build pin".into());
        }
        Ok(bytes)
    }

    pub fn pins() -> Result<[Digest; 4], String> {
        Ok([
            pin(option_env!("EQAPO_APO_SHA256"))?,
            pin(option_env!("EQAPO_APP_SHA256"))?,
            pin(option_env!("EQAPO_HELPER_SHA256"))?,
            pin(option_env!("EQAPO_SETUP_SHA256"))?,
        ])
    }

    pub fn installed() -> Result<PathBuf, String> {
        Ok(program_files()?.join("EqApoModern"))
    }

    fn sibling(p: Payload) -> Result<PathBuf, String> {
        Ok(
            std::env::current_exe()
                .map_err(|e| e.to_string())?
                .with_file_name(FILES[p as usize])
        )
    }

    /// Keep a read-only sharing lease until the child exits to prevent file swaps.
    pub fn lock(path: &Path) -> Result<File, String> {
        check_path(path)?;
        File::options()
            .read(true)
            .share_mode(1)
            .open(path)
            .map_err(|e| e.to_string())
    }

    /// Deny directory renames as well as replacement of the verified worker itself.
    fn lock_parents(path: &Path, leases: &mut Vec<File>) -> Result<(), String> {
        for dir in path.ancestors().skip(1).filter(|p| p.parent().is_some()) {
            let handle = File::options().access_mode(0x80).share_mode(3)
                .custom_flags(0x02000000).open(dir).map_err(|e|e.to_string())?;
            leases.push(handle);
        }
        check_path(path)
    }

    fn hash(path: &Path) -> Result<Digest, String> {
        sha256(&fs::read(path).map_err(|e| e.to_string())?)
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateEventW(attrs: usize, manual: i32, initial: i32, name: *const u16) -> usize;
        fn OpenEventW(access: u32, inherit: i32, name: *const u16) -> usize;
        fn SetEvent(handle: usize) -> i32;
        fn ResetEvent(handle: usize) -> i32;
    }

    pub struct Cancellation(usize);
    impl Drop for Cancellation {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    fn event_name(pid: u32) -> Vec<u16> {
        wide(&format!(r"Local\EqApoModernSetup-{pid}"))
    }

    impl Cancellation {
        pub fn new() -> Result<Self, String> {
            let handle = unsafe { CreateEventW(0, 1, 0, event_name(std::process::id()).as_ptr()) };
            if handle == 0 {
                return Err(last());
            }
            Ok(Self(handle))
        }
        pub fn abort(&self) {
            unsafe {
                SetEvent(self.0);
            }
        }
        pub fn reset(&self) {
            unsafe {
                ResetEvent(self.0);
            }
        }
        fn stopped(&self) -> bool {
            unsafe { WaitForSingleObject(self.0, 0) != 258 }
        }
    }

    pub struct Bootstrap<'a> {
        leases: std::cell::RefCell<Vec<File>>,
        cancel: &'a Cancellation,
    }
    impl<'a> Bootstrap<'a> {
        pub fn new(cancel: &'a Cancellation) -> Self {
            Self { cancel, leases: Default::default() }
        }
    }

    impl Worker for Bootstrap<'_> {
        fn cancelled(&self) -> bool {
            self.cancel.stopped()
        }
        fn present(&self) -> Result<bool, String> {
            apo_present()
        }
        fn digest(&self, p: Payload) -> Result<Digest, String> {
            let path = sibling(p)?;
            if matches!(p, Setup) { lock_parents(&path, &mut self.leases.borrow_mut())?; }
            self.leases.borrow_mut().push(lock(&path)?);
            hash(&path)
        }
        fn setup(&mut self, _: bool) -> Result<i32, String> {
            elevate(&sibling(Setup)?, &format!("--setup {}", std::process::id()))
        }
        fn launch(&mut self) -> Result<(), String> {
            require_unelevated()?;
            let path = installed()?.join(FILES[App as usize]);
            let _lease = lock(&path)?;
            if hash(&path)? != pins()?[App as usize] {
                return Err("Installed app failed verification".into());
            }
            std::process::Command::new(path)
                .arg("--wizard")
                .spawn()
                .map_err(|e| e.to_string())?;
            Ok(())
        }
    }
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteExW(info: *mut Execute) -> i32;
        fn IsUserAnAdmin() -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn WaitForSingleObject(h: usize, ms: u32) -> u32;
        fn GetExitCodeProcess(h: usize, code: *mut i32) -> i32;
        fn CloseHandle(h: usize) -> i32;
    }
    #[repr(C)]
    struct Execute {
        size: u32,
        mask: u32,
        window: usize,
        verb: *const u16,
        file: *const u16,
        args: *const u16,
        dir: *const u16,
        show: i32,
        instance: usize,
        id: usize,
        class: usize,
        key: usize,
        hotkey: u32,
        icon: usize,
        process: usize,
    }

    pub fn require_unelevated() -> Result<(), String> {
        if (unsafe { IsUserAnAdmin() }) != 0 {
            Err("Run without administrator privileges".into())
        } else {
            Ok(())
        }
    }
    pub(crate) fn elevate(path: &Path, args: &str) -> Result<i32, String> {
        require_unelevated()?;
        let verb = wide("runas");
        let file = wide(path.to_str().ok_or("Invalid executable")?);
        let args = wide(args);
        unsafe {
            let mut info: Execute = std::mem::zeroed();
            info.size = std::mem::size_of::<Execute>() as u32;
            info.mask = 0x140;
            info.verb = verb.as_ptr();
            info.file = file.as_ptr();
            info.args = args.as_ptr();
            if ShellExecuteExW(&mut info) == 0 {
                return Err(
                    if std::io::Error::last_os_error().raw_os_error() == Some(1223) {
                        "uac_cancelled".into()
                    } else {
                        last()
                    }
                );
            }
            let mut code = 0;
            let ok =
                WaitForSingleObject(info.process, u32::MAX) == 0 &&
                GetExitCodeProcess(info.process, &mut code) != 0;
            CloseHandle(info.process);
            if !ok {
                return Err("Could not wait for elevated process".into());
            }
            Ok(code)
        }
    }

    /// Worker pins precede the worker's own digest in the packaging build order.
    pub fn setup() -> Result<i32, String> {
        let args: Vec<_> = std::env::args().skip(1).collect();
        let [op, pid] = args.as_slice() else {
            return Err("Setup only".into());
        };
        if (unsafe { IsUserAnAdmin() }) == 0 || op != "--setup" {
            return Err("Setup only".into());
        }
        let pid = pid.parse::<u32>().map_err(|_| "Invalid bootstrap")?;
        let cancel = Cancellation(unsafe { OpenEventW(0x100000, 0, event_name(pid).as_ptr()) });
        if cancel.stopped() {
            return Ok(1223);
        }
        let expected = [
            pin(option_env!("EQAPO_APO_SHA256"))?,
            pin(option_env!("EQAPO_APP_SHA256"))?,
            pin(option_env!("EQAPO_HELPER_SHA256"))?,
        ];
        let mut leases = Vec::new();
        lock_parents(&sibling(Setup)?, &mut leases)?;
        for p in [Apo, App, Helper] {
            let path = sibling(p)?;
            leases.push(lock(&path)?);
            if hash(&path)? != expected[p as usize] {
                return Err("Payload changed".into());
            }
        }
        if cancel.stopped() {
            return Ok(1223);
        }
        if !apo_present()? {
            // Rust's Windows Command uses CreateProcessW with the absolute executable.
            let code = std::process::Command::new(sibling(Apo)?)
                .arg("/S")
                .status()
                .map_err(|e| e.to_string())?
                .code()
                .ok_or("APO installation interrupted")?;
            if code != 0 {
                return Ok(code);
            }
            if !apo_present()? {
                return Err("APO installation was not detected".into());
            }
        }
        if cancel.stopped() {
            return Ok(1223);
        }
        crate::registry_win::set_admin_owner()?;
        let dir = installed()?;
        if !dir.exists() {
            fs::create_dir(&dir).map_err(|e| e.to_string())?;
        }
        crate::registry_win::protected_install(&dir)?;
        for p in [Helper, App] {
            if cancel.stopped() { return Ok(1223); }
            let dest = dir.join(FILES[p as usize]);
            let tmp = dest.with_extension(format!("{}.new", std::process::id()));
            check_path(&tmp)?;
            check_path(&dest)?;
            // Never truncate an existing hard link with elevated permissions.
            let mut file = File::options().create_new(true).write(true).open(&tmp).map_err(|e|e.to_string())?;
            let mut source = File::open(sibling(p)?).map_err(|e|e.to_string())?;
            std::io::copy(&mut source, &mut file).and_then(|_| file.sync_all()).map_err(|e|e.to_string())?;
            drop(file);
            if hash(&tmp)? != expected[p as usize] {
                return Err("Copy verification failed".into());
            }
            fs::rename(tmp, dest).map_err(|e| e.to_string())?;
        }
        Ok(0)
    }
}
