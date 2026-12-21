//! A second copy of the executable has its own lifetime and no console.
//! No config, files or input queue are needed to recover the held mask.
use super::{last, now, send};
use std::{
    mem::size_of,
    os::windows::process::CommandExt,
    process::{self, Child, Command, Stdio},
    ptr::null,
    sync::atomic::{AtomicU64, Ordering::SeqCst},
    thread,
    time::Duration,
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        System::{Memory::*, Threading::*},
    },
};

#[cfg(test)]
const NAME: *const u16 = w!("Local\\TouchDeck_Test_InputGuard_v1");
#[cfg(not(test))]
const NAME: *const u16 = w!("Local\\TouchDeck_InputGuard_v1");
const STALL: u64 = 1500;

#[repr(C, align(8))]
#[derive(Default)]
pub struct Shared {
    owner: AtomicU64,
    pub held: AtomicU64,
    pub beat: AtomicU64,
    guard_beat: AtomicU64,
    stop: AtomicU64,
    ready: AtomicU64,
}
impl Shared {
    pub fn healthy(&self, t: u64) -> bool {
        self.ready.load(SeqCst) != 0
            && self.stop.load(SeqCst) == 0
            && t.saturating_sub(self.guard_beat.load(SeqCst)) < STALL
    }
}

struct Mapping {
    handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}
impl Mapping {
    fn open(create: bool) -> Result<Self, String> {
        let size = size_of::<Shared>();
        let handle = unsafe {
            if create {
                SetLastError(0);
                CreateFileMappingW(
                    INVALID_HANDLE_VALUE,
                    null(),
                    PAGE_READWRITE,
                    0,
                    size as u32,
                    NAME,
                )
            } else {
                OpenFileMappingW(FILE_MAP_WRITE, 0, NAME)
            }
        };
        if handle.is_null() {
            return Err(last("guard shared memory"));
        }
        if create && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe { CloseHandle(handle) };
            return Err("TouchDeck or its recovery helper is already running.".into());
        }
        let view = unsafe { MapViewOfFile(handle, FILE_MAP_WRITE, 0, 0, size) };
        if view.Value.is_null() {
            let e = last("MapViewOfFile");
            unsafe { CloseHandle(handle) };
            return Err(e);
        }
        // New pagefile-backed mappings are zeroed. All shared fields are
        // naturally aligned atomics. No reference outlives this view.
        Ok(Self { handle, view })
    }
    fn state(&self) -> &Shared {
        unsafe { &*self.view.Value.cast::<Shared>() }
    }
}
impl Drop for Mapping {
    fn drop(&mut self) {
        unsafe {
            UnmapViewOfFile(self.view);
            CloseHandle(self.handle);
        }
    }
}

pub struct Guard {
    map: Mapping,
    child: Child,
}
impl Guard {
    pub fn start() -> Result<Self, String> {
        let map = Mapping::open(true)?;
        map.state().owner.store(process::id() as u64, SeqCst);
        map.state().beat.store(now(), SeqCst);
        let mut child = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
            .args(["--guard", &process::id().to_string()])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("starting recovery helper: {e}"))?;
        let start = now();
        while !map.state().healthy(now()) {
            map.state().beat.store(now(), SeqCst);
            if child.try_wait().map_err(|e| e.to_string())?.is_some() || now() - start > 5000 {
                return Err("recovery helper did not start, input remains disabled".into());
            }
            thread::sleep(Duration::from_millis(10));
        }
        Ok(Self { map, child })
    }
    pub fn shared(&self) -> &Shared {
        self.map.state()
    }
    pub fn tick(&mut self, t: u64) -> Result<(), String> {
        let s = self.shared();
        let gap = t.saturating_sub(s.beat.swap(t, SeqCst));
        if gap >= STALL
            || !s.healthy(t)
            || self.child.try_wait().map_err(|e| e.to_string())?.is_some()
        {
            return Err("heartbeat interrupted, stopped for safety".into());
        }
        Ok(())
    }
}

pub fn manual_release(mask: u64) -> Result<(), String> {
    // Require exclusive ownership so this never races a running controller.
    let _exclusive = Mapping::open(true)?;
    if send::emergency_up(mask) {
        Ok(())
    } else {
        Err("Windows blocked the release".into())
    }
}

pub fn watch(pid: u32) -> Result<(), String> {
    watch_with(pid, send::emergency_up)
}

fn watch_with(pid: u32, mut release: impl FnMut(u64) -> bool) -> Result<(), String> {
    let map = Mapping::open(false)?;
    let s = map.state();
    if s.owner.load(SeqCst) != pid as u64 || pid == 0 {
        return Err("guard owner mismatch".into());
    }
    let parent = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if parent.is_null() {
        return Err(last("OpenProcess"));
    }
    s.guard_beat.store(now(), SeqCst);
    s.ready.store(1, SeqCst);
    let mut swept = 0;
    loop {
        let status = unsafe { WaitForSingleObject(parent, 40) };
        let t = now();
        s.guard_beat.store(t, SeqCst);
        if status != WAIT_TIMEOUT {
            break;
        }
        if t.saturating_sub(s.beat.load(SeqCst)) >= STALL {
            s.stop.store(1, SeqCst);
            let mask = s.held.load(SeqCst);
            if mask != swept && release(mask) {
                swept = mask
            }
        }
    }
    unsafe { CloseHandle(parent) };
    // A final sweep after process death also covers a stall inside SendInput.
    let mask = s.held.load(SeqCst);
    if mask != 0 {
        for _ in 0..600 {
            if release(mask) {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(50));
        }
        return Err("emergency release blocked".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use touchdeck::output::{LEFT, RIGHT, SHIFT};
    // Use a separate test mapping and a recorder. No SendInput calls here.
    #[test]
    fn owner_exit_is_observed() {
        const CHILD: &str = "TOUCHDECK_TEST_OWNER";
        const MASK: u64 = LEFT | RIGHT | SHIFT;
        if std::env::var_os(CHILD).is_some() {
            let map = Mapping::open(false).unwrap();
            let s = map.state();
            let start = now();
            while s.ready.load(SeqCst) == 0 {
                assert!(now() - start < 5000);
                s.beat.store(now(), SeqCst);
                thread::sleep(Duration::from_millis(5));
            }
            s.held.store(MASK, SeqCst);
            process::exit(37); // Skip destructors as an abruptly ended owner would.
        }
        let map = Mapping::open(true).unwrap();
        assert!(Mapping::open(true).is_err());
        let mut owner = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "windows::guard::tests::owner_exit_is_observed"])
            .env(CHILD, "1")
            .spawn()
            .unwrap();
        map.state().owner.store(owner.id() as u64, SeqCst);
        map.state().beat.store(now(), SeqCst);
        let mut releases = vec![];
        watch_with(owner.id(), |mask| {
            releases.push(mask);
            releases.len() > 1
        })
        .unwrap();
        assert_eq!(owner.wait().unwrap().code(), Some(37));
        // First attempt was rejected, second must retry precisely the same set.
        assert_eq!(releases, [MASK, MASK]);
    }
}
