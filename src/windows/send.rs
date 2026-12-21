//! The only module that injects input. A single batch carries every edge and
//! movement from one complete frame. The guard uses the same up-event encoder.
use super::{guard::Shared, now, STOP};
use std::sync::atomic::Ordering::SeqCst;
use touchdeck::output::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

pub const TAG: usize = 0x54444B31;
// Fixed physical positions on a US keyboard, independent of the foreground
// thread's layout. Exactly the same code is used if the guard sends key-up.
const SCANS: [u16; 37] = [
    0x1e, 0x30, 0x2e, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18, 0x19,
    0x10, 0x13, 0x1f, 0x14, 0x16, 0x2f, 0x11, 0x2d, 0x15, 0x2c, 0x0b, 0x02, 0x03, 0x04, 0x05, 0x06,
    0x07, 0x08, 0x09, 0x0a, 0x39,
];
fn scan(bit: u64) -> u16 {
    match bit {
        SHIFT => 0x2a,
        CTRL => 0x1d,
        _ => SCANS[bit.trailing_zeros() as usize - 3],
    }
}

pub fn already_down(mask: u64) -> bool {
    bits(mask).any(|bit| {
        let vk = match bit {
            LEFT => VK_LBUTTON,
            RIGHT => VK_RBUTTON,
            MIDDLE => VK_MBUTTON,
            SHIFT => VK_SHIFT,
            CTRL => VK_CONTROL,
            _ => unsafe { MapVirtualKeyW(scan(bit) as u32, MAPVK_VSC_TO_VK) as u16 },
        };
        unsafe { GetAsyncKeyState(vk as i32) < 0 }
    })
}

fn mouse(flags: u32, dx: i32, dy: i32, data: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: TAG,
            },
        },
    }
}

fn encode(event: Event) -> INPUT {
    match event {
        Event::Move(dx, dy) => mouse(MOUSEEVENTF_MOVE | MOUSEEVENTF_MOVE_NOCOALESCE, dx, dy, 0),
        Event::Wheel(clicks) => mouse(MOUSEEVENTF_WHEEL, 0, 0, (clicks * 120) as u32),
        Event::Switch { bit, down } => {
            let flags = match bit {
                LEFT => [MOUSEEVENTF_LEFTUP, MOUSEEVENTF_LEFTDOWN],
                RIGHT => [MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_RIGHTDOWN],
                MIDDLE => [MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MIDDLEDOWN],
                _ => {
                    return INPUT {
                        r#type: INPUT_KEYBOARD,
                        Anonymous: INPUT_0 {
                            ki: KEYBDINPUT {
                                wVk: 0,
                                wScan: scan(bit),
                                dwFlags: KEYEVENTF_SCANCODE
                                    | if down { 0 } else { KEYEVENTF_KEYUP },
                                time: 0,
                                dwExtraInfo: TAG,
                            },
                        },
                    }
                }
            };
            mouse(flags[down as usize], 0, 0, 0)
        }
    }
}

fn insert(input: &[INPUT]) -> usize {
    if input.is_empty() {
        return 0;
    }
    unsafe {
        SendInput(
            input.len() as u32,
            input.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        ) as usize
    }
}

pub struct Sender<'a> {
    pub shared: &'a Shared,
    pub batch: Vec<INPUT>,
}

impl Sink for Sender<'_> {
    fn publish(&mut self, mask: u64) {
        self.shared.held.store(mask, SeqCst)
    }
    fn send(&mut self, events: &[Event]) -> usize {
        self.batch.clear();
        self.batch.extend(events.iter().copied().map(encode));
        // Never suppress a cleanup batch even when our guard is stopping.
        if events
            .iter()
            .any(|e| !matches!(e, Event::Switch { down: false, .. }))
            && (STOP.load(SeqCst) || !self.shared.healthy(now()))
        {
            return 0;
        }
        insert(&self.batch)
    }
}

pub fn emergency_up(mask: u64) -> bool {
    let mut events = Vec::with_capacity(42);
    plan(mask & VALID, Target::default(), &mut events);
    let inputs = events.into_iter().map(encode).collect::<Vec<_>>();
    insert(&inputs) == inputs.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_edges_encode_both_ways() {
        for bit in bits(VALID) {
            let down = encode(Event::Switch { bit, down: true });
            let up = encode(Event::Switch { bit, down: false });
            unsafe {
                if bit <= MIDDLE {
                    assert_eq!(down.r#type, INPUT_MOUSE);
                    assert_eq!(down.Anonymous.mi.dwFlags * 2, up.Anonymous.mi.dwFlags);
                    assert_eq!(up.Anonymous.mi.dwExtraInfo, TAG);
                } else {
                    assert_eq!(up.r#type, INPUT_KEYBOARD);
                    assert_eq!(down.Anonymous.ki.wScan, up.Anonymous.ki.wScan);
                    assert_ne!(up.Anonymous.ki.dwFlags & KEYEVENTF_KEYUP, 0);
                }
            }
        }
    }
    #[test]
    fn motion_is_relative_and_wheel_is_signed() {
        unsafe {
            let m = encode(Event::Move(-2, 8)).Anonymous.mi;
            assert_eq!((m.dx, m.dy, m.dwFlags & MOUSEEVENTF_ABSOLUTE), (-2, 8, 0));
            assert_eq!(encode(Event::Wheel(-1)).Anonymous.mi.mouseData as i32, -120);
        }
    }
}
