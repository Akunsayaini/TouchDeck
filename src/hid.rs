//! HID capabilities are converted into a table once, independently of Win32.
//! The hot path uses HID data indices. Off buttons are absent from HidP_GetData.
use crate::config::Config;
use std::collections::{BTreeMap, BTreeSet};

pub const MAX: usize = 10;
pub const DIGITIZER: u16 = 0x0d;
pub const TOUCHPAD: u16 = 0x05;
const DESKTOP: u16 = 1;
const X: u16 = 0x30;
const Y: u16 = 0x31;
const TIP: u16 = 0x42;
const CONFIDENCE: u16 = 0x47;
const ID: u16 = 0x51;
const COUNT: u16 = 0x54;
const SCAN: u16 = 0x56;

#[derive(Clone, Copy, Debug, Default)]
pub struct Field {
    pub report: u8,
    pub link: u16,
    pub page: u16,
    pub usage: u16,
    pub index: usize,
    pub bits: u16,
    pub logical: [i32; 2],
    pub physical: [i32; 2],
    pub unit: u32,
    pub exponent: u32,
}
impl Field {
    pub fn millimetres(&self) -> Option<f64> {
        let base = match self.unit & 0xff {
            0x11 => 10.,
            0x13 => 25.4,
            _ => return None,
        };
        let n = (self.exponent & 15) as i32;
        let scale = 10f64.powi(if n >= 8 { n - 16 } else { n });
        let mm = (self.physical[1] as f64 - self.physical[0] as f64) * base * scale;
        (10.0..=600.0).contains(&mm).then_some(mm)
    }
    fn raw(self, values: &[Option<u32>]) -> Result<u32, &'static str> {
        values
            .get(self.index)
            .copied()
            .flatten()
            .ok_or("missing HID value")
    }
    fn flag(self, values: &[Option<u32>]) -> bool {
        values.get(self.index).copied().flatten().unwrap_or(0) & 1 != 0
    }
    pub fn fraction(self, raw: u32) -> Result<f64, &'static str> {
        let [lo, hi] = self.logical;
        if hi <= lo || !(1..=32).contains(&self.bits) {
            return Err("invalid HID coordinate bounds");
        }
        let value = if lo < 0 {
            let shift = 32 - self.bits;
            ((raw << shift) as i32 >> shift) as f64
        } else {
            raw as f64
        };
        let f = (value - lo as f64) / (hi as f64 - lo as f64);
        if !(0.0..=1.0).contains(&f) {
            return Err("coordinate out of range");
        }
        Ok(f)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug)]
struct Slot {
    id: Field,
    tip: Field,
    confidence: Field,
    x: Field,
    y: Field,
}

#[derive(Debug)]
pub struct Layout {
    pub report: u8,
    pub size: Size,
    pub fallback: bool,
    count: Field,
    scan: Option<Field>,
    slots: Vec<Slot>,
}

impl Layout {
    pub fn from_fields(fields: &[Field], cfg: &Config) -> Result<Vec<Self>, String> {
        let reports: BTreeSet<_> = fields
            .iter()
            .filter(|f| f.page == DIGITIZER && f.usage == COUNT)
            .map(|f| f.report)
            .collect();
        if reports.is_empty() {
            return Err("no HID contact-count field".into());
        }
        let mut result = vec![];
        for report in reports {
            let mut map = BTreeMap::new();
            let mut links = BTreeSet::new();
            for &f in fields.iter().filter(|f| f.report == report) {
                map.insert((f.link, f.page, f.usage), f);
                if f.page == DIGITIZER && f.usage == ID {
                    links.insert(f.link);
                }
            }
            if links.is_empty() || links.len() > MAX {
                return Err("unsupported HID slot count".into());
            }
            let mut slots = vec![];
            for link in links {
                let get = |page, usage| {
                    map.get(&(link, page, usage))
                        .copied()
                        .ok_or_else(|| format!("missing usage {page:#x}/{usage:#x} in link {link}"))
                };
                let slot = Slot {
                    id: get(DIGITIZER, ID)?,
                    tip: get(DIGITIZER, TIP)?,
                    confidence: get(DIGITIZER, CONFIDENCE)?,
                    x: get(DESKTOP, X)?,
                    y: get(DESKTOP, Y)?,
                };
                for axis in [slot.x, slot.y] {
                    if axis.logical[0] >= axis.logical[1] || !(1..=32).contains(&axis.bits) {
                        return Err("invalid axis descriptor".into());
                    }
                }
                slots.push(slot);
            }
            // The leading valid slots precede padding in *report* order.
            // Link collection numbers are identifiers, not byte offsets.
            slots.sort_by_key(|slot| slot.id.index);
            let width = slots[0].x.millimetres();
            let height = slots[0].y.millimetres();
            let fallback = (cfg.width_mm == 0. && width.is_none())
                || (cfg.height_mm == 0. && height.is_none());
            let size = Size {
                width: if cfg.width_mm > 0. {
                    cfg.width_mm
                } else {
                    width.unwrap_or(105.)
                },
                height: if cfg.height_mm > 0. {
                    cfg.height_mm
                } else {
                    height.unwrap_or(65.)
                },
            };
            let global = |usage| {
                fields
                    .iter()
                    .find(|f| f.report == report && f.page == DIGITIZER && f.usage == usage)
                    .copied()
            };
            result.push(Self {
                report,
                size,
                fallback,
                count: global(COUNT).unwrap(),
                scan: global(SCAN),
                slots,
            });
        }
        Ok(result)
    }

    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    pub fn scalars(&self) -> impl Iterator<Item = Field> + '_ {
        std::iter::once(self.count)
            .chain(self.scan)
            .chain(self.slots.iter().flat_map(|s| [s.id, s.x, s.y]))
    }

    pub fn decode(&self, values: &[Option<u32>]) -> Result<Packet, &'static str> {
        let count = self.count.raw(values)? as usize;
        if count > MAX {
            return Err("excessive contact count");
        }
        let scan = self
            .scan
            .map(|s| s.raw(values).map(|v| v as u16))
            .transpose()?;
        let mut packet = Packet {
            count,
            scan,
            len: self.slots.len(),
            ..Default::default()
        };
        for (slot, dst) in self.slots.iter().zip(&mut packet.contacts) {
            let tip = slot.tip.flag(values);
            let confidence = slot.confidence.flag(values);
            *dst = Contact {
                id: slot.id.raw(values)?,
                tip,
                confidence,
                // Unused slots may contain stale or out-of-range coordinates.
                x: slot.x.fraction(slot.x.raw(values)?).unwrap_or(f64::NAN),
                y: slot.y.fraction(slot.y.raw(values)?).unwrap_or(f64::NAN),
            };
        }
        Ok(packet)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Contact {
    pub id: u32,
    pub tip: bool,
    pub confidence: bool,
    pub x: f64,
    pub y: f64,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Packet {
    pub count: usize,
    pub scan: Option<u16>,
    pub len: usize,
    pub contacts: [Contact; MAX],
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Frame {
    pub scan: Option<u16>,
    pub len: usize,
    pub contacts: [Contact; MAX],
}
impl Frame {
    pub fn slots(&self) -> &[Contact] {
        &self.contacts[..self.len]
    }
    pub fn touching(&self) -> bool {
        self.slots().iter().any(|c| c.tip)
    }
}

#[derive(Default)]
pub struct Assembler {
    pending: Frame,
    expected: usize,
    start: u64,
}
impl Assembler {
    pub fn reset(&mut self) {
        *self = Self::default()
    }
    /// Nonzero count starts a frame. Zero continues it. Include lift slots in
    /// expected, ignore padding and never expose a partial set of contacts.
    pub fn push(&mut self, p: &Packet, now_ms: u64) -> Result<Option<Frame>, &'static str> {
        if p.count > MAX || p.len == 0 || p.len > MAX {
            self.reset();
            return Err("bad packet bounds");
        }
        if p.count > 0 {
            self.pending = Frame {
                scan: p.scan,
                ..Default::default()
            };
            self.expected = p.count;
            self.start = now_ms;
        } else if self.expected == 0 {
            if p.contacts[..p.len].iter().any(|c| c.tip) {
                return Ok(None);
            }
            return Ok(Some(Frame {
                scan: p.scan,
                ..Default::default()
            }));
        } else if self.pending.scan != p.scan || now_ms.saturating_sub(self.start) > 40 {
            self.reset();
            return Ok(None);
        }
        let n = (self.expected - self.pending.len).min(p.len);
        for &c in &p.contacts[..n] {
            if c.tip && c.confidence && (!c.x.is_finite() || !c.y.is_finite()) {
                self.reset();
                return Err("invalid active touch coordinates");
            }
            if self.pending.slots().iter().any(|other| other.id == c.id) {
                self.reset();
                return Err("duplicate contact ID");
            }
            self.pending.contacts[self.pending.len] = c;
            self.pending.len += 1;
        }
        if self.pending.len < self.expected {
            return Ok(None);
        }
        let frame = self.pending;
        self.reset();
        Ok(Some(frame))
    }
}

/// Validate the flexible RAWHID tail, excluding the fixed RAWINPUTHEADER.
pub fn reports(tail: &[u8]) -> Result<std::slice::ChunksExact<'_, u8>, &'static str> {
    if tail.len() < 8 {
        return Err("truncated RAWHID");
    }
    let size = u32::from_le_bytes(tail[..4].try_into().unwrap()) as usize;
    let count = u32::from_le_bytes(tail[4..8].try_into().unwrap()) as usize;
    if size == 0 || count == 0 || count > (tail.len() - 8) / size {
        return Err("invalid RAWHID dimensions");
    }
    Ok(tail[8..8 + size * count].chunks_exact(size))
}
