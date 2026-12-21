//! Each held action has one stable bit, also shared with the crash guard.
pub const LEFT: u64 = 1;
pub const RIGHT: u64 = 2;
pub const MIDDLE: u64 = 4;
pub const KEYS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789 ";
pub const SHIFT: u64 = 1 << 40;
pub const CTRL: u64 = 1 << 41;
pub const VALID: u64 = (1 << 42) - 1;
const MODS: u64 = SHIFT | CTRL;

pub fn button(name: &str) -> Option<u64> {
    match name {
        "shift" => Some(SHIFT),
        "ctrl" => Some(CTRL),
        "space" => Some(1 << 39),
        s if s.len() == 1 => KEYS
            .iter()
            .position(|&k| k == s.as_bytes()[0].to_ascii_lowercase())
            .map(|i| 1 << (i + 3)),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Target {
    pub held: u64,
    pub dx: i32,
    pub dy: i32,
    pub wheel: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Switch { bit: u64, down: bool },
    Move(i32, i32),
    Wheel(i32),
}

pub fn bits(mut mask: u64) -> impl Iterator<Item = u64> {
    std::iter::from_fn(move || {
        if mask == 0 {
            return None;
        }
        let bit = mask & mask.wrapping_neg();
        mask ^= bit;
        Some(bit)
    })
}

pub fn plan(held: u64, next: Target, events: &mut Vec<Event>) {
    events.clear();
    let up = held & !next.held;
    let down = next.held & !held;
    // Release ordinary actions before modifiers. Press modifiers first.
    for (mask, down) in [
        (up & !MODS, false),
        (up & MODS, false),
        (down & MODS, true),
        (down & !MODS, true),
    ] {
        events.extend(bits(mask).map(|bit| Event::Switch { bit, down }));
    }
    if next.dx != 0 || next.dy != 0 {
        events.push(Event::Move(next.dx, next.dy))
    }
    if next.wheel != 0 {
        events.push(Event::Wheel(next.wheel))
    }
}

pub trait Sink {
    /// Publish possible pressed state to the emergency releaser before OS insertion.
    fn publish(&mut self, mask: u64);
    fn send(&mut self, events: &[Event]) -> usize;
}

#[derive(Default)]
pub struct Ledger {
    held: u64,
    events: Vec<Event>,
}
impl Ledger {
    pub fn held(&self) -> u64 {
        self.held
    }

    pub fn apply(&mut self, next: Target, sink: &mut impl Sink) -> bool {
        plan(self.held, next, &mut self.events);
        if self.events.is_empty() {
            return true;
        }
        let previous = self.held;
        self.held |= next.held;
        if previous != self.held {
            sink.publish(self.held)
        }
        let count = sink.send(&self.events);
        if count == self.events.len() {
            if self.held != next.held {
                self.held = next.held;
                sink.publish(self.held);
            }
            true
        } else {
            // A partial batch is ambiguous. Keep the union for an up-only retry.
            if count == 0 && previous != self.held {
                self.held = previous;
                sink.publish(previous);
            }
            false
        }
    }
}
