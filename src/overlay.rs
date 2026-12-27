//! Saydam, tıklamayı engellemeyen gösterge. Direct2D ile belleğe çizilip
//! UpdateLayeredWindow ile ekrana basılır.

use crate::{
    config::{self, Config},
    zones::Zone,
};
use std::{ffi::c_void, mem::size_of, ptr::null_mut};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::*,
        },
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    core::{HSTRING, Result, w},
};
use windows_numerics::{Matrix3x2, Vector2};

pub const W: f32 = 520.0;
pub const H: f32 = 250.0;
const PAD_W: f32 = 236.0;
const PAD_H: f32 = 138.0;

#[derive(Clone, Default)]
pub enum Pill {
    #[default]
    None,
    Slider { zone: Option<Zone>, value: f32 },
    Buttons(Option<usize>),
    Seek(i32),
    Label { icon: String, text: String },
}

/// Çizilecek anlık görüntü.
#[derive(Clone, Default)]
pub struct View {
    pub pad_alpha: f32,
    pub pill_alpha: f32,
    pub finger: Option<(f32, f32)>,
    pub zone: Option<Zone>,
    pub pill: Pill,
}

/// Belleğe çizim için GDI yüzeyi.
struct Surface {
    dc: HDC,
    bmp: HBITMAP,
    bits: *mut c_void,
}

impl Surface {
    fn new(size: SIZE) -> Result<Surface> {
        unsafe {
            let mut s = Surface { dc: CreateCompatibleDC(None), bmp: HBITMAP::default(), bits: null_mut() };
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: size.cx,
                    biHeight: -size.cy,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            s.bmp = CreateDIBSection(Some(s.dc), &bmi, DIB_RGB_COLORS, &mut s.bits, None, 0)?;
            SelectObject(s.dc, s.bmp.into());
            Ok(s)
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            // Bitmap ancak seçili olduğu DC silindikten sonra silinebilir.
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bmp.into());
        }
    }
}

pub struct Overlay {
    size: SIZE,
    scale: f32,
    rt: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    text: IDWriteTextFormat,
    small: IDWriteTextFormat,
    icon: IDWriteTextFormat,
    /// Sonda durur: çizim hedefi yüzeyden önce bırakılmalı.
    surface: Surface,
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }
}

fn glyph(hex: &str) -> String {
    u32::from_str_radix(hex, 16).ok().and_then(char::from_u32).map(String::from).unwrap_or_default()
}

fn zone_color(z: Zone, c: &Config) -> u32 {
    let hex = match z {
        Zone::Volume => &c.renk.ses,
        Zone::Brightness => &c.renk.parlaklik,
        Zone::Seek => &c.renk.sarma,
        Zone::Buttons | Zone::Center => &c.renk.butonlar,
    };
    config::color(hex).unwrap_or(0xFFFFFF)
}

const WHITE: u32 = 0xF2F5F7;
const GLASS: u32 = 0x14181D;

impl Overlay {
    pub fn new(scale: f32) -> Result<Self> {
        unsafe {
            let size = SIZE { cx: (W * scale).ceil() as i32, cy: (H * scale).ceil() as i32 };
            let surface = Surface::new(size)?;

            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let rt = d2d.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                // Küçük bir pencere için GPU sürücüsünü yüklemeye (ve ekran kartını uyandırmaya) değmez.
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            })?;
            rt.BindDC(surface.dc, &RECT { left: 0, top: 0, right: size.cx, bottom: size.cy })?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            rt.SetTransform(&Matrix3x2 { m11: scale, m12: 0.0, m21: 0.0, m22: scale, m31: 0.0, m32: 0.0 });
            let brush = rt.CreateSolidColorBrush(&D2D1_COLOR_F::default(), None)?;

            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = |font: &str, size: f32, weight| -> Result<IDWriteTextFormat> {
                let f = dw.CreateTextFormat(&HSTRING::from(font), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("tr-TR"))?;
                f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                // Sığmayan yazı iki yandan kesilmesin, sonuna "…" gelsin.
                let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
                f.SetTrimming(&trim, &dw.CreateEllipsisTrimmingSign(&f)?)?;
                Ok(f)
            };
            Ok(Overlay {
                size,
                scale,
                rt,
                brush,
                text: format("Segoe UI Variable Text", 14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
                small: format("Segoe UI Variable Small", 11.0, DWRITE_FONT_WEIGHT_NORMAL)?,
                icon: format("Segoe Fluent Icons", 17.0, DWRITE_FONT_WEIGHT_NORMAL)?,
                surface,
            })
        }
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    fn color(&self, rgb: u32, a: f32) -> &ID2D1SolidColorBrush {
        let f = |s: u32| ((rgb >> s) & 255) as f32 / 255.0;
        unsafe { self.brush.SetColor(&D2D1_COLOR_F { r: f(16), g: f(8), b: f(0), a }) };
        &self.brush
    }

    fn fill(&self, r: D2D_RECT_F, radius: f32, rgb: u32, a: f32) {
        unsafe { self.rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, self.color(rgb, a)) };
    }

    fn stroke(&self, r: D2D_RECT_F, radius: f32, rgb: u32, a: f32) {
        unsafe { self.rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, self.color(rgb, a), 1.0, None) };
    }

    fn write(&self, s: &str, f: &IDWriteTextFormat, r: D2D_RECT_F, rgb: u32, a: f32) {
        let u: Vec<u16> = s.encode_utf16().collect();
        unsafe { self.rt.DrawText(&u, f, &r, self.color(rgb, a), D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL) };
    }

    fn glass(&self, r: D2D_RECT_F, radius: f32, a: f32) {
        self.fill(r, radius, GLASS, 0.86 * a);
        self.stroke(r, radius, 0xFFFFFF, 0.14 * a);
    }

    pub fn render(&self, v: &View, c: &Config) -> Result<()> {
        unsafe {
            self.rt.BeginDraw();
            self.rt.Clear(Some(&D2D1_COLOR_F::default()));
        }
        if v.pad_alpha > 0.0 {
            self.pad(v, c);
        }
        if v.pill_alpha > 0.0 {
            self.pill(v, c);
        }
        unsafe { self.rt.EndDraw(None, None) }
    }

    /// Touchpad'in küçük haritası: şeritler ve parmağın yeri.
    fn pad(&self, v: &View, c: &Config) {
        let a = v.pad_alpha;
        let (x, y) = ((W - PAD_W) / 2.0, 6.0);
        self.glass(rect(x, y, PAD_W, PAD_H), 14.0, a);

        let (l, r, t, b) = (c.kenar.sol * PAD_W, c.kenar.sag * PAD_W, c.kenar.ust * PAD_H, c.kenar.alt * PAD_H);
        let g = 4.0;
        let bands = [
            (Zone::Buttons, rect(x + g, y + g, PAD_W - 2.0 * g, t - g), ""),
            (Zone::Brightness, rect(x + g, y + t + g, l - g, PAD_H - t - 2.0 * g), "E706"),
            (Zone::Volume, rect(x + PAD_W - r, y + t + g, r - g, PAD_H - t - 2.0 * g), "E767"),
            (Zone::Seek, rect(x + l + g, y + PAD_H - b, PAD_W - l - r - 2.0 * g, b - g), ""),
        ];
        for (z, rc, icon) in bands {
            if rc.right - rc.left < 6.0 || rc.bottom - rc.top < 6.0 {
                continue;
            }
            let on = v.zone == Some(z);
            let col = zone_color(z, c);
            self.fill(rc, 7.0, col, if on { 0.55 } else { 0.16 } * a);
            self.stroke(rc, 7.0, col, if on { 1.0 } else { 0.55 } * a);
            let ia = if on { 1.0 } else { 0.8 } * a;
            match z {
                Zone::Buttons => {
                    let w = (rc.right - rc.left) / c.buton.len() as f32;
                    for (i, b) in c.buton.iter().enumerate() {
                        self.write(&glyph(&b.ikon), &self.icon, rect(rc.left + w * i as f32, rc.top, w, rc.bottom - rc.top), WHITE, ia);
                    }
                }
                Zone::Seek => {
                    self.write(&glyph("EB9E"), &self.icon, rect(rc.left + 4.0, rc.top, 26.0, rc.bottom - rc.top), WHITE, ia);
                    self.write(&glyph("EB9D"), &self.icon, rect(rc.right - 30.0, rc.top, 26.0, rc.bottom - rc.top), WHITE, ia);
                }
                _ => self.write(&glyph(icon), &self.icon, rc, WHITE, ia),
            }
        }
        if let Some((fx, fy)) = v.finger {
            let col = v.zone.map_or(WHITE, |z| zone_color(z, c));
            let p = Vector2 { x: x + 8.0 + fx * (PAD_W - 16.0), y: y + 8.0 + fy * (PAD_H - 16.0) };
            unsafe {
                self.rt.FillEllipse(&D2D1_ELLIPSE { point: p, radiusX: 12.0, radiusY: 12.0 }, self.color(col, 0.35 * a));
                self.rt.FillEllipse(&D2D1_ELLIPSE { point: p, radiusX: 5.0, radiusY: 5.0 }, self.color(0xFFFFFF, 0.95 * a));
            }
        }
    }

    fn pill(&self, v: &View, c: &Config) {
        let a = v.pill_alpha;
        let top = PAD_H + 22.0;
        let bar = |w: f32, h: f32| rect((W - w) / 2.0, top, w, h);
        match &v.pill {
            Pill::None => {}
            Pill::Slider { zone, value } => {
                let z = zone.unwrap_or(Zone::Volume);
                let r = bar(290.0, 46.0);
                self.glass(r, 23.0, a);
                let icon = match z {
                    Zone::Brightness => "E706",
                    _ if *value < 0.5 => "E74F",
                    _ => "E767",
                };
                self.write(&glyph(icon), &self.icon, rect(r.left + 10.0, top, 34.0, 46.0), WHITE, a);
                let (bx, bw) = (r.left + 52.0, 176.0);
                self.fill(rect(bx, top + 20.0, bw, 6.0), 3.0, 0xFFFFFF, 0.18 * a);
                let filled = bw * value / 100.0;
                if filled > 0.5 {
                    self.fill(rect(bx, top + 20.0, filled.max(6.0), 6.0), 3.0, zone_color(z, c), a);
                }
                self.write(&format!("{value:.0}"), &self.text, rect(r.right - 56.0, top, 46.0, 46.0), WHITE, a);
            }
            Pill::Buttons(sel) => {
                let n = c.buton.len() as f32;
                let w = (n * 84.0 + 12.0).min(W - 4.0);
                let r = bar(w, 66.0);
                self.glass(r, 18.0, a);
                let cell = (w - 12.0) / n;
                for (i, b) in c.buton.iter().enumerate() {
                    let x = r.left + 6.0 + cell * i as f32;
                    let on = *sel == Some(i);
                    if on {
                        self.fill(rect(x + 1.0, top + 6.0, cell - 2.0, 54.0), 13.0, zone_color(Zone::Buttons, c), 0.45 * a);
                    }
                    let ta = if on { 1.0 } else { 0.72 } * a;
                    self.write(&glyph(&b.ikon), &self.icon, rect(x, top + 8.0, cell, 28.0), WHITE, ta);
                    self.write(&b.ad, &self.small, rect(x, top + 36.0, cell, 18.0), WHITE, ta);
                }
            }
            Pill::Seek(d) => {
                let (icon, t) = if *d < 0 { ("EB9E", "Geri") } else { ("EB9D", "İleri") };
                self.label(icon, t, zone_color(Zone::Seek, c), bar(130.0, 46.0), a);
            }
            Pill::Label { icon, text } => {
                let w = 84.0 + text.chars().count() as f32 * 8.5;
                self.label(icon, text, WHITE, bar(w.min(W - 4.0), 46.0), a);
            }
        }
    }

    fn label(&self, icon: &str, text: &str, rgb: u32, r: D2D_RECT_F, a: f32) {
        self.glass(r, 23.0, a);
        self.write(&glyph(icon), &self.icon, rect(r.left + 12.0, r.top, 34.0, 46.0), rgb, a);
        self.write(text, &self.text, rect(r.left + 46.0, r.top, r.right - r.left - 60.0, 46.0), WHITE, a);
    }

    /// Çizimi verilen çalışma alanının alt ortasına basar.
    pub fn present(&self, hwnd: HWND, wa: &RECT) -> Result<()> {
        unsafe {
            let pos = POINT { x: (wa.left + wa.right - self.size.cx) / 2, y: wa.bottom - self.size.cy - (8.0 * self.scale) as i32 };
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            UpdateLayeredWindow(hwnd, None, Some(&pos), Some(&self.size), Some(self.surface.dc), Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA)
        }
    }

    /// Çizimi düz bir arka plan üzerine BMP olarak kaydeder (`--onizleme`).
    pub fn save_bmp(&self, path: &std::path::Path, bg: [u8; 3]) -> std::io::Result<()> {
        let (w, h) = (self.size.cx as usize, self.size.cy as usize);
        let src = unsafe { std::slice::from_raw_parts(self.surface.bits as *const u8, w * h * 4) };
        let mut out = Vec::with_capacity(54 + src.len());
        out.extend(b"BM");
        out.extend((54 + src.len() as u32).to_le_bytes());
        out.extend(0u32.to_le_bytes());
        out.extend(54u32.to_le_bytes());
        out.extend(40u32.to_le_bytes());
        out.extend((w as i32).to_le_bytes());
        out.extend((-(h as i32)).to_le_bytes());
        out.extend(1u16.to_le_bytes());
        out.extend(32u16.to_le_bytes());
        out.extend([0u8; 24]);
        for p in src.chunks_exact(4) {
            let k = 255 - p[3] as u32;
            out.extend((0..3).map(|i| (p[i] as u32 + bg[i] as u32 * k / 255).min(255) as u8));
            out.push(255);
        }
        std::fs::write(path, out)
    }
}

/// İmlecin bulunduğu ekranın çalışma alanı ve ölçeği.
pub fn screen() -> (RECT, f32) {
    unsafe {
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let monitor = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let (mut x, mut y) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y);
        (info.rcWork, x as f32 / 96.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Threading::{GR_GDIOBJECTS, GetCurrentProcess, GetGuiResources};

    #[test]
    fn yuzeyi_yeniden_kurmak_bellek_sizdirmaz() {
        let count = || unsafe { GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS) };
        let before = count();
        for _ in 0..100 {
            Overlay::new(1.0).unwrap();
        }
        assert!(count() < before + 50, "GDI nesnesi {before} -> {}", count());
    }

    #[test]
    fn uzun_buton_adinin_basi_gorunur() {
        let mut c = config::parse(config::DEFAULT).unwrap();
        let o = Overlay::new(1.0).unwrap();
        let mut draw = |name: String| {
            c.buton[0].ad = name;
            o.render(&View { pill_alpha: 1.0, pill: Pill::Buttons(None), ..Default::default() }, &c).unwrap();
            unsafe { std::slice::from_raw_parts(o.surface.bits as *const u8, (o.size.cx * o.size.cy * 4) as usize) }.to_vec()
        };
        // Yalnızca ilk iki karakterin sırası farklı, yani genişlikleri aynı: baş taraf kesiliyorsa aynı görünürler.
        let rest = "0".repeat(40);
        assert!(draw(format!("18{rest}")) != draw(format!("81{rest}")));
    }
}
