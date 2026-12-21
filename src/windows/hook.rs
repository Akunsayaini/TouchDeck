//! The low-level mouse hook has no source-device handle. This is deliberately
//! exclusive while playing. A time-limited flag fails open if the reader freezes.
use super::{last, now, send, STOP};
use std::{
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicU64, Ordering::SeqCst},
        mpsc,
    },
    thread,
};
use windows_sys::Win32::{
    Foundation::*,
    System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
    UI::WindowsAndMessaging::*,
};

static UNTIL: AtomicU64 = AtomicU64::new(0);
pub fn allow() {
    UNTIL.store(0, SeqCst)
}
pub fn block(t: u64) {
    UNTIL.store(t + 1000, SeqCst)
}

unsafe extern "system" fn filter(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && UNTIL.load(SeqCst) > now() && !STOP.load(SeqCst) {
        let m = &*(l as *const MSLLHOOKSTRUCT);
        if m.flags & LLMHF_INJECTED == 0 || m.dwExtraInfo != send::TAG {
            return 1;
        }
    }
    CallNextHookEx(null_mut(), code, w, l)
}

pub struct Hook {
    tid: u32,
    worker: Option<thread::JoinHandle<()>>,
}
impl Hook {
    pub fn start() -> Result<Self, String> {
        let (tx, rx) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("mouse-filter".into())
            .spawn(move || unsafe {
                let mut msg = MSG::default();
                PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
                let hook =
                    SetWindowsHookExW(WH_MOUSE_LL, Some(filter), GetModuleHandleW(null()), 0);
                if hook.is_null() {
                    let _ = tx.send(Err(last("WH_MOUSE_LL")));
                    return;
                }
                if tx.send(Ok(GetCurrentThreadId())).is_ok() {
                    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                        DispatchMessageW(&msg);
                    }
                }
                // Only an unexpected loop exit should stop the reader. Normal
                // disarm clears the lease before posting WM_QUIT.
                if UNTIL.swap(0, SeqCst) != 0 {
                    STOP.store(true, SeqCst);
                }
                UnhookWindowsHookEx(hook);
            })
            .map_err(|e| e.to_string())?;
        let tid = rx.recv().map_err(|_| "mouse thread failed")??;
        Ok(Self {
            tid,
            worker: Some(worker),
        })
    }
}
impl Drop for Hook {
    fn drop(&mut self) {
        allow();
        if unsafe { PostThreadMessageW(self.tid, WM_QUIT, 0, 0) } != 0 {
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }
}
