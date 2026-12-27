//! Precision Touchpad raporlarını Raw Input ile okur.

use crate::contacts::{Contacts, Touch};
use std::{
    collections::HashMap,
    ffi::c_void,
    mem::size_of,
    time::{Duration, Instant},
};
use windows::Win32::{
    Devices::HumanInterfaceDevice::*,
    Foundation::*,
    UI::Input::*,
};

const DIGITIZER: u16 = 0x0D;
const DESKTOP: u16 = 0x01;
const TOUCHPAD: u16 = 0x05;
const CONTACT_COUNT: u16 = 0x54;
const CONTACT_ID: u16 = 0x51;
const TIP: u16 = 0x42;
/// Aygıtın "bu gerçekten parmak, avuç içi değil" biti.
const CONFIDENCE: u16 = 0x47;
const X: u16 = 0x30;
const Y: u16 = 0x31;

/// Rapor akışı bu kadar kesilirse parmağın kalktığı varsayılır.
const STALE_MS: u128 = 300;

struct Device {
    prep: Vec<u64>,
    /// Parmak başına bir link collection.
    fingers: Vec<u16>,
    has_confidence: bool,
    x: (f32, f32),
    y: (f32, f32),
}

impl Device {
    fn prep(&self) -> PHIDP_PREPARSED_DATA {
        PHIDP_PREPARSED_DATA(self.prep.as_ptr() as _)
    }

    fn open(h: HANDLE) -> Option<Device> {
        unsafe {
            let mut size = 0u32;
            GetRawInputDeviceInfoW(Some(h), RIDI_PREPARSEDDATA, None, &mut size);
            if size == 0 {
                return None;
            }
            let mut prep = vec![0u64; (size as usize).div_ceil(8)];
            if GetRawInputDeviceInfoW(Some(h), RIDI_PREPARSEDDATA, Some(prep.as_mut_ptr() as *mut c_void), &mut size) == u32::MAX {
                return None;
            }
            let mut d = Device { prep, fingers: Vec::new(), has_confidence: false, x: (0.0, 1.0), y: (0.0, 1.0) };
            let mut caps = HIDP_CAPS::default();
            if HidP_GetCaps(d.prep(), &mut caps) != HIDP_STATUS_SUCCESS {
                return None;
            }
            let mut n = caps.NumberInputValueCaps;
            let mut vals = vec![HIDP_VALUE_CAPS::default(); n as usize];
            if HidP_GetValueCaps(HidP_Input, vals.as_mut_ptr(), &mut n, d.prep()) != HIDP_STATUS_SUCCESS {
                return None;
            }
            for v in &vals[..n as usize] {
                let usage = v.Anonymous.NotRange.Usage;
                let range = (v.LogicalMin as f32, v.LogicalMax as f32);
                match (v.UsagePage, usage) {
                    (DESKTOP, X) => {
                        d.x = range;
                        d.fingers.push(v.LinkCollection);
                    }
                    (DESKTOP, Y) => d.y = range,
                    _ => {}
                }
            }
            let mut n = caps.NumberInputButtonCaps;
            let mut buttons = vec![HIDP_BUTTON_CAPS::default(); n as usize];
            if HidP_GetButtonCaps(HidP_Input, buttons.as_mut_ptr(), &mut n, d.prep()) == HIDP_STATUS_SUCCESS {
                d.has_confidence = buttons[..n as usize].iter().any(|b| {
                    let (lo, hi) = if b.IsRange != 0 { (b.Anonymous.Range.UsageMin, b.Anonymous.Range.UsageMax) } else { (b.Anonymous.NotRange.Usage, b.Anonymous.NotRange.Usage) };
                    b.UsagePage == DIGITIZER && (lo..=hi).contains(&CONFIDENCE)
                });
            }
            d.fingers.sort_unstable();
            d.fingers.dedup();
            (!d.fingers.is_empty() && d.x.1 > d.x.0 && d.y.1 > d.y.0).then_some(d)
        }
    }

    fn value(&self, report: &[u8], page: u16, link: u16, usage: u16) -> Option<u32> {
        let mut v = 0;
        let st = unsafe { HidP_GetUsageValue(HidP_Input, page, Some(link), usage, &mut v, self.prep(), report) };
        (st == HIDP_STATUS_SUCCESS).then_some(v)
    }

    /// (dokunuyor mu, parmak mı)
    fn state(&self, report: &mut [u8], link: u16) -> (bool, bool) {
        let mut list = [0u16; 16];
        let mut n = list.len() as u32;
        let st = unsafe { HidP_GetUsages(HidP_Input, DIGITIZER, Some(link), list.as_mut_ptr(), &mut n, self.prep(), report) };
        let on = if st == HIDP_STATUS_SUCCESS { &list[..n as usize] } else { &[] };
        (on.contains(&TIP), !self.has_confidence || on.contains(&CONFIDENCE))
    }
}

#[derive(Default)]
pub struct Touchpad {
    devices: HashMap<isize, Option<Device>>,
    contacts: Contacts,
    remaining: u32,
    last: Option<Instant>,
}

impl Touchpad {
    pub fn register(hwnd: HWND) -> windows::core::Result<()> {
        let dev = RAWINPUTDEVICE { usUsagePage: DIGITIZER, usUsage: TOUCHPAD, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd };
        unsafe { RegisterRawInputDevices(&[dev], size_of::<RAWINPUTDEVICE>() as u32) }
    }

    /// O an pad'de duran parmaklar kalkana kadar yok sayılır.
    pub fn ignore_current(&mut self) {
        if self.touching() {
            self.contacts.ignore_current();
        } else {
            self.contacts = Contacts::default();
        }
    }

    pub fn touching(&self) -> bool {
        self.contacts.any() && self.last.is_some_and(|t| t.elapsed().as_millis() < STALE_MS)
    }

    /// Son rapordan beri geçen süre.
    pub fn quiet(&self) -> Duration {
        self.last.map_or(Duration::MAX, |t| t.elapsed())
    }

    /// WM_INPUT mesajını işler; touchpad raporuysa ana parmağın durumunu verir.
    pub fn read(&mut self, lparam: LPARAM) -> Vec<Touch> {
        self.parse(lparam).unwrap_or_default()
    }

    fn parse(&mut self, lparam: LPARAM) -> Option<Vec<Touch>> {
        let header = size_of::<RAWINPUTHEADER>();
        let mut size = 0u32;
        let h = HRAWINPUT(lparam.0 as _);
        unsafe { GetRawInputData(h, RID_INPUT, None, &mut size, header as u32) };
        if (size as usize) < header + 8 {
            return None;
        }
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        let got = unsafe { GetRawInputData(h, RID_INPUT, Some(buf.as_mut_ptr() as *mut c_void), &mut size, header as u32) };
        if got == u32::MAX || (got as usize) < header + 8 {
            return None;
        }
        let head = unsafe { &*(buf.as_ptr() as *const RAWINPUTHEADER) };
        if head.dwType != RIM_TYPEHID.0 {
            return None;
        }
        let dev = head.hDevice;
        let bytes = unsafe { std::slice::from_raw_parts_mut(buf.as_mut_ptr() as *mut u8, got as usize) };
        let word = |i: usize| u32::from_ne_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
        let (len, count) = (word(header), word(header + 4));
        if len == 0 {
            return None;
        }

        let d = self.devices.entry(dev.0 as isize).or_insert_with(|| Device::open(dev)).as_ref()?;

        if self.last.is_none_or(|t| t.elapsed().as_millis() >= STALE_MS) {
            self.contacts.forget();
            self.remaining = 0;
        }
        self.last = Some(Instant::now());

        let mut out = Vec::new();
        for report in bytes[header + 8..].chunks_exact_mut(len).take(count) {
            // Çok parmaklı kare birden çok rapora bölünebilir: sayı yalnızca ilkinde gelir.
            match d.value(report, DIGITIZER, 0, CONTACT_COUNT) {
                Some(n) if n > 0 => self.remaining = n,
                _ => {}
            }
            for &link in d.fingers.iter().take(self.remaining as usize) {
                self.remaining -= 1;
                let Some(id) = d.value(report, DIGITIZER, link, CONTACT_ID) else { continue };
                let (tip, finger) = d.state(report, link);
                let (Some(x), Some(y)) = (d.value(report, DESKTOP, link, X), d.value(report, DESKTOP, link, Y)) else { continue };
                let norm = |v: u32, r: (f32, f32)| ((v as f32 - r.0) / (r.1 - r.0)).clamp(0.0, 1.0);
                match self.contacts.update(id, tip, finger, (norm(x, d.x), norm(y, d.y))) {
                    Touch::None => {}
                    t => out.push(t),
                }
            }
        }
        Some(out)
    }
}

/// Bağlı touchpad'lerin özeti (tanı ve açılış kontrolü için).
pub fn describe() -> Vec<String> {
    unsafe {
        let sz = size_of::<RAWINPUTDEVICELIST>() as u32;
        let mut n = 0;
        GetRawInputDeviceList(None, &mut n, sz);
        let mut list = vec![RAWINPUTDEVICELIST::default(); n as usize];
        let got = GetRawInputDeviceList(Some(list.as_mut_ptr()), &mut n, sz);
        if got == u32::MAX {
            return Vec::new();
        }
        list.iter()
            .take(got as usize)
            .filter(|d| {
                let mut info = RID_DEVICE_INFO { cbSize: size_of::<RID_DEVICE_INFO>() as u32, ..Default::default() };
                let mut size = info.cbSize;
                let r = GetRawInputDeviceInfoW(Some(d.hDevice), RIDI_DEVICEINFO, Some(&mut info as *mut _ as *mut c_void), &mut size);
                r != u32::MAX && info.dwType == RIM_TYPEHID && info.Anonymous.hid.usUsagePage == DIGITIZER && info.Anonymous.hid.usUsage == TOUCHPAD
            })
            .filter_map(|d| Device::open(d.hDevice))
            .map(|d| format!("rapor başına {} parmak, avuç içi ayrımı {}, X {:?}, Y {:?}", d.fingers.len(), if d.has_confidence { "var" } else { "yok" }, d.x, d.y))
            .collect()
    }
}
