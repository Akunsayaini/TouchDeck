use crate::output::{button, LEFT, MIDDLE, RIGHT};
use std::collections::HashSet;

pub const TEMPLATE: &str = include_str!("../touchdeck.example.ini");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Aim,
    Hold(u64),
    Slow,
    Wheel(i32),
    Ignore,
}

#[derive(Clone, Debug)]
struct Zone {
    edges: [f64; 4],
    action: Action,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub split: f64,
    pub speed: f64,
    pub acceleration: f64,
    pub right_multiplier: f64,
    pub slow_multiplier: f64,
    pub invert_y: bool,
    pub timeout_ms: u64,
    pub width_mm: f64,
    pub height_mm: f64,
    pub device: usize,
    zones: Vec<Zone>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            split: 50.0,
            speed: 12.0,
            acceleration: 0.0,
            right_multiplier: 1.0,
            slow_multiplier: 0.35,
            invert_y: false,
            timeout_ms: 500,
            width_mm: 0.0,
            height_mm: 0.0,
            device: 0,
            zones: vec![],
        }
    }
}

fn number(s: &str, lo: f64, hi: f64) -> Result<f64, String> {
    s.parse::<f64>()
        .ok()
        .filter(|n| (lo..=hi).contains(n))
        .ok_or_else(|| format!("expected {lo} to {hi}, got '{s}'"))
}

fn zone(value: &str) -> Result<Zone, String> {
    let parts: Vec<_> = value.split(',').map(str::trim).collect();
    let [x1, y1, x2, y2, name] = parts[..] else {
        return Err("zone requires four percentages and one action".into());
    };
    let percent = |s| number(s, 0., 100.);
    let edges = [percent(x1)?, percent(y1)?, percent(x2)?, percent(y2)?];
    if edges[0] >= edges[2] || edges[1] >= edges[3] {
        return Err("empty or reversed zone".into());
    }
    let action = match name {
        "aim" => Action::Aim,
        "left" => Action::Hold(LEFT),
        "right" => Action::Hold(RIGHT),
        "middle" => Action::Hold(MIDDLE),
        "slow" => Action::Slow,
        "wheel_up" => Action::Wheel(1),
        "wheel_down" => Action::Wheel(-1),
        "ignore" => Action::Ignore,
        _ => Action::Hold(
            name.strip_prefix("key:")
                .and_then(button)
                .ok_or_else(|| format!("unknown action '{name}'"))?,
        ),
    };
    Ok(Zone { edges, action })
}

impl Config {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut c = Self::default();
        let mut seen = HashSet::new();
        for (i, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let line_no = i + 1;
            let Some((k, v)) = line.split_once('=') else {
                return Err(format!("line {line_no} needs '='"));
            };
            let (k, v) = (k.trim(), v.trim());
            if k != "zone" && !seen.insert(k) {
                return Err(format!("line {line_no} repeats {k}"));
            }
            c.set(k, v)
                .map_err(|e| format!("line {line_no}, {k}: {e}"))?;
        }
        Ok(c)
    }

    fn set(&mut self, k: &str, v: &str) -> Result<(), String> {
        match k {
            "split" => self.split = number(v, 1., 99.)?,
            "speed" => self.speed = number(v, 0.01, 200.)?,
            "acceleration" => self.acceleration = number(v, 0., 5.)?,
            "right_multiplier" => self.right_multiplier = number(v, 0.01, 5.)?,
            "slow_multiplier" => self.slow_multiplier = number(v, 0.01, 1.)?,
            "invert_y" => self.invert_y = v.parse().map_err(|_| "use true or false")?,
            "timeout_ms" => {
                self.timeout_ms = v
                    .parse()
                    .ok()
                    .filter(|n| (100..=3000).contains(n))
                    .ok_or("use an integer from 100 to 3000")?
            }
            "width_mm" | "height_mm" => {
                let size = number(v, 0., 600.)?;
                if size > 0. && size < 10. {
                    return Err("use 0 or at least 10 mm".into());
                }
                if k == "width_mm" {
                    self.width_mm = size
                } else {
                    self.height_mm = size
                }
            }
            "device" => self.device = v.parse().map_err(|_| "use a zero-based device number")?,
            "zone" if self.zones.len() < 32 => self.zones.push(zone(v)?),
            "zone" => return Err("maximum 32 extra zones".into()),
            _ => return Err(format!("unknown setting '{k}'")),
        }
        Ok(())
    }

    /// For an explicit emergency reset when both controller processes are gone.
    pub fn recovery_mask(&self) -> u64 {
        self.zones
            .iter()
            .fold(LEFT | RIGHT | MIDDLE, |mask, z| match z.action {
                Action::Hold(bit) => mask | bit,
                _ => mask,
            })
    }

    pub fn action(&self, x: f64, y: f64) -> Action {
        let (x, y) = (100. * x, 100. * y);
        for z in &self.zones {
            let [l, t, r, b] = z.edges;
            if x >= l && (x < r || r == 100.) && y >= t && (y < b || b == 100.) {
                return z.action;
            }
        }
        if x < self.split {
            Action::Hold(LEFT)
        } else {
            Action::Aim
        }
    }
}
