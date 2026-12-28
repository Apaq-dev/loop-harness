//! Keep-awake power assertion, held for the duration of an active session so
//! the machine won't *idle*-sleep mid-run. Acquire returns a guard; dropping it
//! releases the assertion (so cancelling a run also releases it).
//!
//! Honest limit: closing a laptop lid (esp. macOS on battery) forces sleep
//! regardless — software can't defeat that. For long unattended runs, use an
//! always-on machine.

/// RAII keep-awake guard. Platform-specific internals; same public API.
pub struct KeepAwake {
    #[cfg(not(windows))]
    child: Option<std::process::Child>,
    #[cfg(windows)]
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    #[cfg(windows)]
    handle: Option<std::thread::JoinHandle<()>>,
}

impl KeepAwake {
    /// Acquire a best-effort keep-awake assertion. Never fails — if the
    /// platform mechanism is unavailable the guard is simply inert.
    #[cfg(target_os = "macos")]
    pub fn acquire(_reason: &str) -> Self {
        // `caffeinate` prevents idle (-i) and system (-s) sleep until killed.
        let child = std::process::Command::new("caffeinate")
            .args(["-i", "-m", "-s"])
            .spawn()
            .ok();
        KeepAwake { child }
    }

    #[cfg(target_os = "linux")]
    pub fn acquire(reason: &str) -> Self {
        let child = std::process::Command::new("systemd-inhibit")
            .args(["--what=idle:sleep", "--mode=block", "--why"])
            .arg(reason)
            .args(["sleep", "infinity"])
            .spawn()
            .ok();
        KeepAwake { child }
    }

    #[cfg(windows)]
    pub fn acquire(_reason: &str) -> Self {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        use std::time::Duration;
        use windows_sys::Win32::System::Power::{
            SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
        };

        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        // The execution-state flag is thread-affine, so hold it on a dedicated
        // thread for the whole lifetime of the guard.
        let handle = std::thread::spawn(move || {
            unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
            while !stop2.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(250));
            }
            unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
        });
        KeepAwake {
            stop,
            handle: Some(handle),
        }
    }

    // Fallback for other unix targets.
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "linux")))]
    pub fn acquire(_reason: &str) -> Self {
        KeepAwake { child: None }
    }
}

impl Drop for KeepAwake {
    #[cfg(not(windows))]
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    #[cfg(windows)]
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}
