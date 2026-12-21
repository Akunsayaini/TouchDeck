//! Raw Input and hid.dll. This module owns every buffer handed to the HID parser.
use super::last;
use std::mem::size_of;
use std::ptr::{null_mut, read_unaligned};
use touchdeck::{
    config::Config,
    hid::{self, Field, Layout, Packet, Size, DIGITIZER, TOUCHPAD},
};
use windows_sys::Win32::{
    Devices::HumanInterfaceDevice::*,
    Foundation::{HANDLE, HWND},
    UI::Input::*,
};

pub fn register(hwnd: HWND) -> Result<(), String> {
    let rid = RAWINPUTDEVICE {
        usUsagePage: DIGITIZER,
        usUsage: TOUCHPAD,
        dwFlags: RIDEV_INPUTSINK | RIDEV_DEVNOTIFY,
        hwndTarget: hwnd,
    };
    if unsafe { RegisterRawInputDevices(&rid, 1, size_of::<RAWINPUTDEVICE>() as u32) } == 0 {
        return Err(last("RegisterRawInputDevices"));
    }
    Ok(())
}

pub struct Pad {
    pub handle: HANDLE,
    vid: u32,
    pid: u32,
}
impl Pad {
    pub fn describe(&self, index: usize) {
        println!(
            "[{index}] Precision Touchpad  VID {:04X}  PID {:04X}",
            self.vid, self.pid
        );
    }
}
pub fn enumerate() -> Result<Vec<Pad>, String> {
    // Device arrival between the size query and the read is legal.
    for _ in 0..3 {
        let mut n = 0;
        let stride = size_of::<RAWINPUTDEVICELIST>() as u32;
        if unsafe { GetRawInputDeviceList(null_mut(), &mut n, stride) } == u32::MAX {
            return Err(last("GetRawInputDeviceList"));
        }
        let mut list = vec![RAWINPUTDEVICELIST::default(); n as usize];
        let read = unsafe { GetRawInputDeviceList(list.as_mut_ptr(), &mut n, stride) };
        if read == u32::MAX {
            continue;
        }
        let mut pads = Vec::new();
        for d in list
            .iter()
            .take(read as usize)
            .filter(|d| d.dwType == RIM_TYPEHID)
        {
            let mut len = size_of::<RID_DEVICE_INFO>() as u32;
            let mut info = RID_DEVICE_INFO {
                cbSize: len,
                ..Default::default()
            };
            if unsafe {
                GetRawInputDeviceInfoW(
                    d.hDevice,
                    RIDI_DEVICEINFO,
                    (&mut info as *mut RID_DEVICE_INFO).cast(),
                    &mut len,
                )
            } == u32::MAX
                || info.dwType != RIM_TYPEHID
            {
                continue;
            }
            let h = unsafe { info.Anonymous.hid };
            if h.usUsagePage == DIGITIZER && h.usUsage == TOUCHPAD {
                pads.push(Pad {
                    handle: d.hDevice,
                    vid: h.dwVendorId,
                    pid: h.dwProductId,
                });
            }
        }
        return Ok(pads);
    }
    Err(last("reading raw device list"))
}

fn check(code: i32, op: &str) -> Result<(), String> {
    if code == HIDP_STATUS_SUCCESS {
        Ok(())
    } else {
        Err(format!("{op} failed, HID status 0x{code:08x}"))
    }
}

// Each range expands into scalar usages with consecutive data indices.
fn expand(fields: &mut Vec<Field>, base: Field, range: (u16, u16, u16, u16)) -> Result<(), String> {
    let (first, last, min, max) = range;
    if first > last || min > max {
        return Err("invalid HID usage range".into());
    }
    for offset in 0..=(last - first).min(max - min) {
        if fields.len() >= 65536 {
            return Err("descriptor too large".into());
        }
        fields.push(Field {
            usage: first + offset,
            index: (min + offset) as usize,
            ..base
        });
    }
    Ok(())
}

fn fields(data: isize, caps: &HIDP_CAPS) -> Result<Vec<Field>, String> {
    let mut out = vec![];
    let mut nv = caps.NumberInputValueCaps;
    if nv == 0 {
        return Err("no input values".into());
    }
    let mut values = vec![HIDP_VALUE_CAPS::default(); nv as usize];
    check(
        unsafe { HidP_GetValueCaps(HidP_Input, values.as_mut_ptr(), &mut nv, data) },
        "HidP_GetValueCaps",
    )?;
    for v in values.iter().take(nv as usize) {
        let f = Field {
            report: v.ReportID,
            link: v.LinkCollection,
            page: v.UsagePage,
            bits: v.BitSize,
            logical: [v.LogicalMin, v.LogicalMax],
            physical: [v.PhysicalMin, v.PhysicalMax],
            unit: v.Units,
            exponent: v.UnitsExp,
            ..Default::default()
        };
        if v.IsRange {
            let r = unsafe { v.Anonymous.Range };
            expand(
                &mut out,
                f,
                (r.UsageMin, r.UsageMax, r.DataIndexMin, r.DataIndexMax),
            )?;
        } else {
            let r = unsafe { v.Anonymous.NotRange };
            out.push(Field {
                usage: r.Usage,
                index: r.DataIndex as usize,
                ..f
            });
        }
    }
    let mut nb = caps.NumberInputButtonCaps;
    if nb > 0 {
        let mut buttons = vec![HIDP_BUTTON_CAPS::default(); nb as usize];
        check(
            unsafe { HidP_GetButtonCaps(HidP_Input, buttons.as_mut_ptr(), &mut nb, data) },
            "HidP_GetButtonCaps",
        )?;
        for v in buttons.iter().take(nb as usize) {
            let f = Field {
                report: v.ReportID,
                link: v.LinkCollection,
                page: v.UsagePage,
                bits: 1,
                logical: [0, 1],
                ..Default::default()
            };
            if v.IsRange {
                let r = unsafe { v.Anonymous.Range };
                expand(
                    &mut out,
                    f,
                    (r.UsageMin, r.UsageMax, r.DataIndexMin, r.DataIndexMax),
                )?;
            } else {
                let r = unsafe { v.Anonymous.NotRange };
                out.push(Field {
                    usage: r.Usage,
                    index: r.DataIndex as usize,
                    ..f
                });
            }
        }
    }
    Ok(out)
}

pub struct Device {
    pub handle: HANDLE,
    sole: bool,
    preparsed: Vec<u64>,
    layouts: Vec<Layout>,
    length: usize,
    data: Vec<HIDP_DATA>,
    values: Vec<Option<u32>>,
    report: Vec<u8>,
}

impl Device {
    pub fn open(pad: &Pad, sole: bool, cfg: &Config) -> Result<Self, String> {
        let handle = pad.handle;
        let mut bytes = 0;
        if unsafe { GetRawInputDeviceInfoW(handle, RIDI_PREPARSEDDATA, null_mut(), &mut bytes) }
            == u32::MAX
            || !(1..=4_194_304).contains(&bytes)
        {
            return Err(last("RIDI_PREPARSEDDATA size"));
        }
        let mut preparsed = vec![0u64; (bytes as usize).div_ceil(8)];
        let ptr = preparsed.as_mut_ptr();
        if unsafe { GetRawInputDeviceInfoW(handle, RIDI_PREPARSEDDATA, ptr.cast(), &mut bytes) }
            == u32::MAX
        {
            return Err(last("RIDI_PREPARSEDDATA"));
        }
        let pp = ptr as isize;
        let mut caps = HIDP_CAPS::default();
        check(unsafe { HidP_GetCaps(pp, &mut caps) }, "HidP_GetCaps")?;
        if (caps.UsagePage, caps.Usage) != (DIGITIZER, TOUCHPAD) {
            return Err("wrong HID collection".into());
        }
        let layouts = Layout::from_fields(&fields(pp, &caps)?, cfg)?;
        let length = caps.InputReportByteLength as usize;
        let max = unsafe { HidP_MaxDataListLength(HidP_Input, pp) } as usize;
        let indices = caps.NumberInputDataIndices as usize;
        if length == 0 || max == 0 || max > 65536 || indices == 0 {
            return Err("invalid input report size or indices".into());
        }
        for l in &layouts {
            println!(
                "  Report {} | {} slots/packet | {:.1} x {:.1} mm{}",
                l.report,
                l.capacity(),
                l.size.width,
                l.size.height,
                if l.fallback {
                    " (estimated axis, see width_mm / height_mm)"
                } else {
                    ""
                }
            );
        }
        Ok(Self {
            handle,
            sole,
            preparsed,
            layouts,
            length,
            data: vec![HIDP_DATA::default(); max],
            values: vec![None; indices],
            report: vec![0; length],
        })
    }

    pub fn accepts(&self, handle: HANDLE) -> bool {
        handle == self.handle || (handle.is_null() && self.sole)
    }

    fn decode(&mut self, bytes: &[u8]) -> Result<Option<(Packet, Size)>, String> {
        let Some(layout) = self
            .layouts
            .iter()
            .find(|l| bytes.first() == Some(&l.report))
        else {
            return Ok(None);
        };
        if bytes.len() != self.length {
            return Err(format!(
                "expected {} bytes in HID report, received {}",
                self.length,
                bytes.len()
            ));
        }
        self.report.copy_from_slice(bytes);
        let mut n = self.data.len() as u32;
        check(
            unsafe {
                HidP_GetData(
                    HidP_Input,
                    self.data.as_mut_ptr(),
                    &mut n,
                    self.preparsed.as_ptr() as isize,
                    self.report.as_mut_ptr(),
                    self.report.len() as u32,
                )
            },
            "HidP_GetData",
        )?;
        self.values.fill(None);
        for item in self.data.iter().take(n as usize) {
            let dst = self
                .values
                .get_mut(item.DataIndex as usize)
                .ok_or("HID index outside capability list")?;
            // For a button only the low bit is consulted. On buttons appear in
            // this list, off buttons are implicit. Values use the full DWORD.
            *dst = Some(unsafe { item.Anonymous.RawValue });
        }
        // Some value arrays are omitted by HidP_GetData. Use the first
        // scalar in the exact link collection for a missing coordinate.
        for field in layout.scalars() {
            let slot = self
                .values
                .get_mut(field.index)
                .ok_or("invalid HID field index")?;
            if slot.is_none() {
                let mut raw = 0;
                check(
                    unsafe {
                        HidP_GetUsageValue(
                            HidP_Input,
                            field.page,
                            field.link,
                            field.usage,
                            &mut raw,
                            self.preparsed.as_ptr() as isize,
                            self.report.as_mut_ptr(),
                            self.length as u32,
                        )
                    },
                    "HidP_GetUsageValue",
                )?;
                *slot = Some(raw);
            }
        }
        Ok(Some((layout.decode(&self.values)?, layout.size)))
    }
}

pub struct Reader {
    buffer: Vec<u64>,
}
impl Default for Reader {
    fn default() -> Self {
        Self {
            buffer: vec![0; 512],
        }
    }
}
impl Reader {
    pub fn read(
        &mut self,
        raw: HRAWINPUT,
        dev: &mut Device,
        mut consume: impl FnMut(Packet, Size) -> Result<(), String>,
    ) -> Result<(), String> {
        const HEAD: usize = size_of::<RAWINPUTHEADER>();
        let mut size = (self.buffer.len() * 8) as u32;
        let read = |dst, size| unsafe { GetRawInputData(raw, RID_INPUT, dst, size, HEAD as u32) };
        let mut n = read(self.buffer.as_mut_ptr().cast(), &mut size);
        if n == u32::MAX {
            if read(null_mut(), &mut size) == u32::MAX || !(1..=4_194_304).contains(&size) {
                return Err(last("raw input size"));
            }
            self.buffer.resize((size as usize).div_ceil(8), 0);
            n = read(self.buffer.as_mut_ptr().cast(), &mut size);
        }
        if n == u32::MAX {
            return Err(last("GetRawInputData"));
        }
        if (n as usize) < HEAD || n as usize > self.buffer.len() * 8 {
            return Err("truncated input header".into());
        }
        // The fixed header is followed by the variable-length RAWHID, which
        // may be shorter than Rust's complete RAWINPUT union.
        let head = unsafe { read_unaligned(self.buffer.as_ptr().cast::<RAWINPUTHEADER>()) };
        if head.dwType != RIM_TYPEHID || !dev.accepts(head.hDevice) {
            return Ok(());
        }
        if head.dwSize > n || (head.dwSize as usize) < HEAD {
            return Err("bad RAWINPUT size".into());
        }
        let bytes = unsafe {
            std::slice::from_raw_parts(self.buffer.as_ptr().cast::<u8>(), head.dwSize as usize)
        };
        for report in hid::reports(&bytes[HEAD..])? {
            if let Some((packet, size)) = dev.decode(report)? {
                consume(packet, size)?
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranges_preserve_order() {
        let mut fields = vec![];
        expand(&mut fields, Field::default(), (0x30, 0x31, 9, 10)).unwrap();
        assert_eq!((fields[1].usage, fields[1].index), (0x31, 10));
        assert!(expand(&mut fields, Field::default(), (3, 1, 1, 2)).is_err());
    }
}
