use crate::config::{Action, Config};
use crate::hid::{Contact, Frame, Size, MAX};
use crate::output::{Target, RIGHT};

#[derive(Clone, Copy)]
struct Track {
    point: Contact,
    action: Action,
}

pub struct Engine {
    cfg: Config,
    tracks: Vec<Track>,
    scratch: Vec<Track>,
    primary: Option<u32>,
    residual: [f64; 2],
    last_ms: Option<u64>,
    last_scan: Option<u16>,
}

impl Engine {
    pub fn new(cfg: Config) -> Self {
        Self {
            cfg,
            tracks: Vec::with_capacity(MAX),
            scratch: Vec::with_capacity(MAX),
            primary: None,
            residual: [0.; 2],
            last_ms: None,
            last_scan: None,
        }
    }

    pub fn reset(&mut self) {
        self.tracks.clear();
        self.scratch.clear();
        self.primary = None;
        self.residual = [0.; 2];
        self.last_ms = None;
        self.last_scan = None;
    }

    pub fn expired(&self, now_ms: u64) -> bool {
        !self.tracks.is_empty()
            && self
                .last_ms
                .is_some_and(|t| now_ms.saturating_sub(t) >= self.cfg.timeout_ms)
    }

    fn elapsed_ms(&self, scan: Option<u16>, now_ms: u64) -> f64 {
        if let (Some(old), Some(new)) = (self.last_scan, scan) {
            let ticks = new.wrapping_sub(old);
            if (1..=1000).contains(&ticks) {
                return ticks as f64 * 0.1;
            }
        }
        let dt = now_ms.saturating_sub(self.last_ms.unwrap_or(now_ms));
        if dt == 0 {
            8.0
        } else {
            dt as f64
        }
    }

    pub fn update(&mut self, frame: &Frame, size: Size, now_ms: u64) -> Target {
        if self.expired(now_ms) {
            self.reset()
        }
        let dt = self.elapsed_ms(frame.scan, now_ms);
        self.last_scan = frame.scan;
        self.last_ms = Some(now_ms);
        self.scratch.clear();
        let mut out = Target::default();
        let mut slow = false;
        let mut n_aim = 0;
        let mut chosen: Option<Contact> = None;
        for &point in frame.slots().iter().filter(|p| p.tip) {
            let previous = self.tracks.iter().find(|t| t.point.id == point.id);
            // Once rejected, quarantine the ID until lift, even if confidence flips back.
            let action = if !point.confidence {
                Action::Ignore
            } else if let Some(t) = previous {
                t.action
            } else {
                self.cfg.action(point.x, point.y)
            };
            self.scratch.push(Track { point, action });
            match action {
                Action::Aim => {
                    n_aim += 1;
                    // Stable primary wins. For simultaneous arrivals prefer the leftmost.
                    if Some(point.id) == self.primary
                        || chosen.is_none_or(|p| {
                            Some(p.id) != self.primary && (point.x, point.id) < (p.x, p.id)
                        })
                    {
                        chosen = Some(point);
                    }
                }
                Action::Hold(mask) => out.held |= mask,
                Action::Slow => slow = true,
                Action::Wheel(d) if previous.is_none() => out.wheel += d,
                _ => {}
            }
        }
        if n_aim >= 2 {
            out.held |= RIGHT
        }
        let id = chosen.map(|p| p.id);
        if id != self.primary {
            // Never subtract positions belonging to two different fingers.
            self.residual = [0.; 2];
        } else if let Some(p) = chosen {
            if let Some(t) = self.tracks.iter().find(|t| t.point.id == p.id) {
                let dx = (p.x - t.point.x) * size.width;
                let dy = (p.y - t.point.y) * size.height;
                let distance = dx.hypot(dy);
                // A teleported ID or a long pause rebases the pointer without a jump.
                if distance <= 30. && dt <= 100. {
                    let boost = 1. + self.cfg.acceleration * (distance * 1000. / dt / 300.).min(1.);
                    let mut gain = self.cfg.speed * boost;
                    if out.held & RIGHT != 0 {
                        gain *= self.cfg.right_multiplier
                    }
                    if slow {
                        gain *= self.cfg.slow_multiplier
                    }
                    out.dx = accumulate(&mut self.residual[0], dx * gain);
                    out.dy = accumulate(
                        &mut self.residual[1],
                        dy * gain * if self.cfg.invert_y { -1. } else { 1. },
                    );
                } else {
                    self.residual = [0.; 2]
                }
            }
        }
        self.primary = id;
        std::mem::swap(&mut self.tracks, &mut self.scratch);
        out
    }
}

fn accumulate(remainder: &mut f64, delta: f64) -> i32 {
    let total = delta + *remainder;
    // Round half toward +infinity to keep +/- half-count ties stationary.
    let whole = (total + 0.5).floor();
    *remainder = total - whole;
    whole as i32
}

/// Off-mode observations prevent an old contact from becoming a fresh press
/// on re-enable. A missing last lift stops blocking after the stale deadline.
#[derive(Default)]
pub struct Gate {
    pub active: bool,
    waiting: bool,
    touch_ms: Option<u64>,
}
impl Gate {
    pub fn enable(&mut self, now: u64, timeout: u64) {
        self.waiting = self
            .touch_ms
            .is_some_and(|t| now.saturating_sub(t) < timeout);
        self.active = true;
    }
    pub fn disable(&mut self) {
        self.active = false;
        self.waiting = false
    }
    pub fn frame(&mut self, touching: bool, now: u64, timeout: u64) -> bool {
        if !touching
            || self
                .touch_ms
                .is_none_or(|t| now.saturating_sub(t) >= timeout)
        {
            self.waiting = false;
        }
        self.touch_ms = touching.then_some(now);
        self.active && !self.waiting
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rounding_preserves_signed_displacement() {
        let mut frac = 0.;
        let mut emitted = 0;
        let mut total = 0.;
        for n in 0..5000 {
            let d = ((n * 317) % 283 - 141) as f64 / 97.;
            emitted += accumulate(&mut frac, d);
            total += d;
            assert!((total - emitted as f64 - frac).abs() < 1e-9);
            assert!((-0.5..=0.5).contains(&frac));
        }
    }

    #[test]
    fn zero_or_impossible_scan_delta_uses_host_clock() {
        let mut e = Engine::new(Config::default());
        e.last_scan = Some(180);
        e.last_ms = Some(100);
        assert_eq!(e.elapsed_ms(Some(180), 113), 13.);
        assert_eq!(e.elapsed_ms(Some(179), 115), 15.);
        assert_eq!(e.elapsed_ms(None, 100), 8.);
        assert_eq!(e.elapsed_ms(Some(260), 101), 8.);
    }
}
