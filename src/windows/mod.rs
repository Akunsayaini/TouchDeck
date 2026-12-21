//! The only platform-specific code. No message loop or timers are involved in
//! translating a complete report to output, apart from dispatching WM_INPUT.
mod guard;
mod hook;
mod raw;
mod send;

use std::{
    env, fs,
    io::{self, Write},
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering::SeqCst},
    thread,
    time::Duration,
};
use touchdeck::{
    config::{Config, TEMPLATE},
    engine::{Engine, Gate},
    hid::{Assembler, Packet, Size},
    output::{Ledger, Target, LEFT, MIDDLE, RIGHT},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        System::{
            Console::*, LibraryLoader::GetModuleHandleW, RemoteDesktop::*,
            SystemInformation::GetTickCount64,
        },
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
};

static STOP: AtomicBool = AtomicBool::new(false);
static FINISHED: AtomicBool = AtomicBool::new(false);
static DISARM: AtomicBool = AtomicBool::new(false);
fn now() -> u64 {
    unsafe { GetTickCount64() }
}
fn last(op: &str) -> String {
    format!("{op}: {}", io::Error::last_os_error())
}

unsafe extern "system" fn console(event: u32) -> i32 {
    STOP.store(true, SeqCst);
    hook::allow();
    if event != CTRL_C_EVENT && event != CTRL_BREAK_EVENT {
        // Returning from CTRL_CLOSE_EVENT terminates the process immediately.
        // Allow the normal reader to serialize the final release first.
        for _ in 0..180 {
            if FINISHED.load(SeqCst) {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
    1
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_CLOSE | WM_ENDSESSION | WM_QUERYENDSESSION => {
            STOP.store(true, SeqCst);
            hook::allow();
            1
        }
        WM_POWERBROADCAST | WM_WTSSESSION_CHANGE => {
            DISARM.store(true, SeqCst);
            hook::allow();
            1
        }
        _ => DefWindowProcW(hwnd, msg, w, l),
    }
}

struct Window(HWND);
impl Window {
    fn create() -> Result<Self, String> {
        let instance = unsafe { GetModuleHandleW(null()) };
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: w!("TouchDeckHiddenInput"),
            ..Default::default()
        };
        if unsafe { RegisterClassW(&class) } == 0 {
            return Err(last("RegisterClassW"));
        }
        // A hidden top-level window also receives power and end-session broadcasts.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class.lpszClassName,
                w!("TouchDeck"),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null(),
            )
        };
        if hwnd.is_null() {
            return Err(last("CreateWindowExW"));
        }
        let window = Self(hwnd);
        if unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) } == 0 {
            eprintln!("Session notifications unavailable. Focus and timeout checks remain active.");
        }
        raw::register(hwnd)?;
        Ok(window)
    }
    fn hotkeys(&self) -> Result<(), String> {
        for (i, mods) in [0, MOD_SHIFT, MOD_CONTROL, MOD_SHIFT | MOD_CONTROL]
            .into_iter()
            .enumerate()
        {
            for (base, vk) in [(1, VK_F8), (2, VK_F9)] {
                if unsafe {
                    RegisterHotKey(self.0, base + 2 * i as i32, MOD_NOREPEAT | mods, vk as u32)
                } == 0
                {
                    if i == 0 {
                        return Err(last("F8 or F9 already in use"));
                    }
                    eprintln!("A modified F8/F9 shortcut is in use. Release modifiers before using hotkeys.");
                }
            }
        }
        Ok(())
    }
}
impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            for id in 1..=8 {
                UnregisterHotKey(self.0, id);
            }
            WTSUnRegisterSessionNotification(self.0);
            DestroyWindow(self.0);
        }
    }
}

fn settings() -> Result<Config, String> {
    let path = env::current_exe()
        .map_err(|e| e.to_string())?
        .with_file_name("touchdeck.ini");
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(mut f) => f
            .write_all(TEMPLATE.as_bytes())
            .map_err(|e| e.to_string())?,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => {
            return Err(format!(
                "cannot create {} ({e}). Extract to a writable folder.",
                path.display()
            ))
        }
    }
    let s = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Config::parse(&s).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn run() -> Result<(), String> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [mode, pid] if mode == "--guard" => {
            return guard::watch(pid.parse().map_err(|_| "invalid PID")?)
        }
        [mode] if mode == "--help" || mode == "-h" => {
            println!("touchdeck.exe [--list | --monitor | --check | --release | --help]\nDefault: F8 toggles for the current window. F9 quits.\n--monitor prints contacts and predicted output only.");
            return Ok(());
        }
        [mode] if mode == "--release" => {
            guard::manual_release(settings()?.recovery_mask())?;
            println!("Sent up events for mouse buttons and configured keys.");
            return Ok(());
        }
        [mode] if mode == "--check" => {
            let cfg = settings()?;
            let mut guard = guard::Guard::start()?;
            guard.tick(now())?;
            println!(
                "Configuration and independent guard OK. Split {}%. No touchpad was tested.",
                cfg.split
            );
            return Ok(());
        }
        [] => {}
        [mode] if mode == "--list" || mode == "--monitor" => {}
        _ => return Err("unknown arguments. Use --help.".into()),
    }
    let monitor = args.first().is_some_and(|s| s == "--monitor");
    let list = args.first().is_some_and(|s| s == "--list");
    let cfg = if list { Config::default() } else { settings()? };
    let window = Window::create()?;
    let pads = raw::enumerate()?;
    if pads.is_empty() {
        return Err("No Precision Touchpad HID collection (0D/05) found. Turn on the touchpad and use a local Windows session.".into());
    }
    if list {
        for (i, pad) in pads.iter().enumerate() {
            pad.describe(i);
            if let Err(e) = raw::Device::open(pad, pads.len() == 1, &cfg) {
                println!("  Unsupported: {e}")
            }
        }
        return Ok(());
    }
    let pad = pads
        .get(cfg.device)
        .ok_or("invalid device number. Check --list and touchdeck.ini.")?;
    pad.describe(cfg.device);
    let mut device = raw::Device::open(pad, pads.len() == 1, &cfg)?;
    if unsafe { SetConsoleCtrlHandler(Some(console), 1) } == 0 {
        return Err(last("SetConsoleCtrlHandler"));
    }
    let result = if monitor {
        println!("MONITOR ONLY. No suppression or injection. Press Ctrl+C to exit.");
        let mut play = Play::new(cfg, None);
        pump(&mut device, &mut play)
    } else {
        window.hotkeys()?;
        let guard = guard::Guard::start()?;
        println!("OFF | Focus the game and press F8. F9 exits. While ON, other mouse input is blocked.\nLeft {:.0}% holds LMB. Right aims. Add a second right finger for RMB.",cfg.split);
        let mut play = Play::new(cfg, Some(guard));
        pump(&mut device, &mut play)
    };
    FINISHED.store(true, SeqCst);
    unsafe { SetConsoleCtrlHandler(Some(console), 0) };
    result
}

struct Play {
    engine: Engine,
    timeout: u64,
    gate: Gate,
    bound: HWND,
    assembler: Assembler,
    filter: Option<hook::Hook>,
    guard: Option<guard::Guard>,
    ledger: Ledger,
    batch: Vec<INPUT>,
    last_tick: u64,
    enabled_at: u32,
}
impl Play {
    fn new(cfg: Config, guard: Option<guard::Guard>) -> Self {
        Self {
            timeout: cfg.timeout_ms,
            engine: Engine::new(cfg),
            gate: Gate::default(),
            bound: null_mut(),
            assembler: Assembler::default(),
            guard,
            filter: None,
            ledger: Ledger::default(),
            batch: Vec::with_capacity(44),
            last_tick: 0,
            enabled_at: 0,
        }
    }

    fn emit(&mut self, next: Target) -> Result<(), String> {
        let Some(guard) = &self.guard else {
            return Ok(());
        };
        if send::already_down(next.held & !self.ledger.held()) {
            return Err("a mapped input was already down, stopped to avoid taking it over".into());
        }
        let mut sink = send::Sender {
            shared: guard.shared(),
            batch: std::mem::take(&mut self.batch),
        };
        let ok = self.ledger.apply(next, &mut sink);
        self.batch = sink.batch;
        if !ok {
            return Err("Windows did not accept a complete input batch. Check game privileges and input settings.".into());
        }
        Ok(())
    }

    fn off(&mut self) -> Result<(), String> {
        hook::allow();
        self.gate.disable();
        self.bound = null_mut();
        self.engine.reset();
        self.assembler.reset();
        let result = self.emit(Target::default());
        self.filter.take();
        result
    }

    fn toggle(&mut self, t: u64, stamp: u32) -> Result<(), String> {
        if self.gate.active {
            self.off()?;
            println!("OFF");
        } else {
            let focus = unsafe { GetForegroundWindow() };
            if focus.is_null()
                || send::already_down(LEFT | RIGHT | MIDDLE)
                || unsafe {
                    GetAsyncKeyState(VK_XBUTTON1 as i32) < 0
                        || GetAsyncKeyState(VK_XBUTTON2 as i32) < 0
                }
            {
                println!("OFF | Release mouse buttons, focus the game and press F8.");
                return Ok(());
            }
            self.filter = Some(hook::Hook::start()?);
            if unsafe { GetForegroundWindow() } != focus || STOP.load(SeqCst) {
                return self.off();
            }
            self.enabled_at = stamp;
            self.bound = focus;
            self.gate.enable(t, self.timeout);
            self.assembler.reset();
            self.engine.reset();
            hook::block(t);
            println!("ON | F8 off, F9 quit");
        }
        Ok(())
    }

    fn check(&mut self, t: u64) -> Result<(), String> {
        if let Some(g) = self.guard.as_mut() {
            if t.saturating_sub(self.last_tick) >= 16 {
                g.tick(t)?;
                self.last_tick = t;
            }
        }
        let disarm = DISARM.swap(false, SeqCst);
        if self.gate.active {
            if disarm || unsafe { GetForegroundWindow() } != self.bound {
                self.off()?;
                println!("OFF | Window or session changed.");
            } else {
                hook::block(t);
                if self.engine.expired(t) {
                    self.emit(Target::default())?;
                    self.engine.reset();
                    self.assembler.reset();
                }
            }
        }
        Ok(())
    }

    fn packet(&mut self, packet: Packet, size: Size, stamp: u32) -> Result<(), String> {
        let t = now();
        let Some(frame) = self.assembler.push(&packet, t)? else {
            return Ok(());
        };
        if self.guard.is_none() {
            let target = self.engine.update(&frame, size, t);
            print!("scan {:?} ", frame.scan);
            for p in frame.slots() {
                print!(
                    "#{} {} ({:.1}%,{:.1}%) ",
                    p.id,
                    if !p.tip {
                        "up"
                    } else if p.confidence {
                        "tip"
                    } else {
                        "palm"
                    },
                    100. * p.x,
                    100. * p.y
                );
            }
            println!(
                "| L={} R={} delta=({},{}) mask={:#x} wheel={}",
                target.held & LEFT != 0,
                target.held & RIGHT != 0,
                target.dx,
                target.dy,
                target.held,
                target.wheel
            );
            return Ok(());
        }
        if self.gate.active && (stamp.wrapping_sub(self.enabled_at) as i32) < 0 {
            return Ok(());
        }
        if !self.gate.frame(frame.touching(), t, self.timeout) {
            return Ok(());
        }
        if STOP.load(SeqCst)
            || DISARM.load(SeqCst)
            || unsafe { GetForegroundWindow() } != self.bound
        {
            return self.off();
        }
        let target = self.engine.update(&frame, size, t);
        self.emit(target)
    }
}
impl Drop for Play {
    fn drop(&mut self) {
        hook::allow();
        for _ in 0..20 {
            if self.ledger.held() == 0 || self.emit(Target::default()).is_ok() {
                return;
            }
            thread::sleep(Duration::from_millis(15));
        }
        // The guard retains its mapping and retries when this process exits.
    }
}

fn pump(device: &mut raw::Device, play: &mut Play) -> Result<(), String> {
    let mut reader = raw::Reader::default();
    let mut msg = MSG::default();
    while !STOP.load(SeqCst) {
        let t = now();
        play.check(t)?;
        if unsafe { PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) } == 0 {
            // The timeout services idle checks only. New packets wake immediately.
            if unsafe {
                MsgWaitForMultipleObjectsEx(0, null(), 16, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
            } == WAIT_FAILED
            {
                return Err(last("MsgWaitForMultipleObjectsEx"));
            }
            continue;
        }
        match msg.message {
            WM_QUIT => break,
            WM_HOTKEY if msg.wParam % 2 == 0 => break,
            WM_HOTKEY => play.toggle(now(), msg.time)?,
            WM_INPUT_DEVICE_CHANGE
                if msg.wParam == GIDC_REMOVAL as usize && msg.lParam as HANDLE == device.handle =>
            {
                return Err("touchpad removed. Restart after reconnecting.".into())
            }
            WM_INPUT => {
                let age = (now() as u32).wrapping_sub(msg.time) as i32;
                let result = if play.gate.active && age > 150 {
                    play.off().map(|_| println!("OFF | Stale input queue."))
                } else {
                    reader.read(msg.lParam as _, device, |packet, size| {
                        play.packet(packet, size, msg.time)
                    })
                };
                // Forward for foreground Raw Input handle cleanup, even on errors.
                unsafe { DefWindowProcW(msg.hwnd, msg.message, msg.wParam, msg.lParam) };
                result?;
            }
            _ => unsafe {
                DispatchMessageW(&msg);
            },
        }
    }
    play.off()
}
