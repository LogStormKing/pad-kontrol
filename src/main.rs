#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! pad-kontrol: seçilen tuş basılıyken touchpad'i kontrol paneline çevirir.

mod actions;
mod config;
mod contacts;
mod input;
mod keys;
mod log;
mod mouse;
mod overlay;
mod touchpad;
mod zones;

use actions::Action;
use input::{Msg, WM_WAKE};
use overlay::{Overlay, Pill, View};
use std::{
    cell::RefCell,
    mem::size_of,
    sync::{
        OnceLock,
        atomic::Ordering,
        mpsc::{Receiver, Sender, channel},
    },
    time::{Duration, Instant, SystemTime},
};
use windows::{
    Win32::{
        Foundation::*,
        Media::Audio::Endpoints::IAudioEndpointVolume,
        System::{Com::*, Diagnostics::ToolHelp::*, LibraryLoader::GetModuleHandleW, Threading::CreateMutexW},
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
    core::{HSTRING, w},
};
use zones::{Event, Zone};

const ICON_KEY: &str = "E765";
const ICON_WARN: &str = "E783";
const WM_TRAY: u32 = WM_APP + 2;
const TIMER_FRAME: usize = 1;
const TIMER_HOUSEKEEPING: usize = 2;
const MENU_CONFIG: usize = 1;
const MENU_EXIT: usize = 2;
const MENU_KEY: usize = 3;
/// Tuş seçme modunun süresi.
const PICK_TIME: Duration = Duration::from_secs(8);
/// Bir eylemden sonra göstergenin ekranda kalma süresi.
const LINGER: Duration = Duration::from_millis(900);

/// Kısa basışlarda ve kısayollarda panel bir an parlayıp sönmesin diye beklenen süre.
/// Pad'e dokunulursa beklemeden açılır.
const PANEL_DELAY: Duration = Duration::from_millis(180);
/// Touchpad bu sürede bulunamazsa kullanıcıya söylenir.
const PAD_PATIENCE: Duration = Duration::from_secs(30);

struct App {
    hwnd: HWND,
    overlay: Overlay,
    /// Göstergenin çıkacağı ekranın çalışma alanı.
    work: RECT,
    rx: Receiver<Msg>,
    brightness_tx: Sender<u8>,
    audio: Option<IAudioEndpointVolume>,
    view: View,
    held: bool,
    held_since: Instant,
    /// Ses veya parlaklığın küsuratlı hedef değeri. None: okunamadı.
    value: Option<f32>,
    pill_until: Instant,
    animating: bool,
    config_time: Option<SystemTime>,
    picking_until: Option<Instant>,
    /// Touchpad bulununca girdi thread'ine verilecek uç. None: thread çalışıyor.
    waiting: Option<Sender<Msg>>,
    started: Instant,
    pad_warned: bool,
    /// Uygulamayı kapatan hata.
    failed: Option<String>,
    /// Ekranda bildirilmiş ayar hatası; aynı hata tekrar tekrar gösterilmez.
    config_error: Option<String>,
}

thread_local!(static APP: RefCell<Option<App>> = const { RefCell::new(None) });

fn with(f: impl FnOnce(&mut App)) {
    APP.with(|a| {
        if let Ok(mut g) = a.try_borrow_mut()
            && let Some(app) = g.as_mut()
        {
            f(app)
        }
    })
}

impl App {
    fn drain(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Hold(on) => {
                    self.held = on;
                    self.held_since = Instant::now();
                    if on {
                        self.retarget();
                    } else {
                        self.view.finger = None;
                        self.view.zone = None;
                        // Yarım kalan buton seçimi iptal oldu, ekranda kalmasın.
                        if matches!(self.view.pill, Pill::Buttons(_)) {
                            self.pill_until = Instant::now();
                        }
                    }
                }
                Msg::Finger(p) => self.view.finger = p,
                Msg::Gesture(e) => self.gesture(e),
                Msg::Picked(vk) => self.picked(vk),
                Msg::Quit => unsafe { PostQuitMessage(0) },
            }
        }
        self.animate();
    }

    fn animate(&mut self) {
        if !self.animating {
            self.animating = true;
            self.retarget();
            unsafe { SetTimer(Some(self.hwnd), TIMER_FRAME, 15, None) };
        }
    }

    /// Göstergeyi imlecin bulunduğu ekrana ve onun ölçeğine göre ayarlar.
    fn retarget(&mut self) {
        let (work, scale) = overlay::screen();
        self.work = work;
        if scale != self.overlay.scale()
            && let Ok(o) = Overlay::new(scale)
        {
            self.overlay = o;
        }
    }

    /// Hook'lar ancak touchpad bulununca kurulur. Oturum açılışında biraz geç hazır
    /// olabilir, kapatılmış da olabilir: o zaman açılması beklenir.
    fn look_for_pad(&mut self, pads: Vec<String>) {
        if pads.is_empty() {
            if !self.pad_warned && self.started.elapsed() > PAD_PATIENCE {
                self.pad_warned = true;
                log!("touchpad bulunamadı, bekleniyor");
                self.notice(ICON_WARN, "Touchpad bulunamadı, bekleniyor", Duration::from_secs(6));
            }
            return;
        }
        let Some(tx) = self.waiting.take() else { return };
        log!("touchpad: {pads:?}, tuş: {}, deneme modu: {}", config::get().tus.name(), actions::dry());
        if let Err(e) = input::start(self.hwnd, tx) {
            self.failed = Some(e);
            unsafe { PostQuitMessage(0) };
        }
    }

    fn show(&mut self, p: Pill) {
        self.view.pill = p;
        self.pill_until = Instant::now() + LINGER;
    }

    /// Bir süre ekranda kalan bilgi yazısı.
    fn notice(&mut self, icon: &str, text: impl Into<String>, time: Duration) {
        self.show(Pill::Label { icon: icon.into(), text: text.into() });
        self.pill_until = Instant::now() + time;
        self.animate();
    }

    fn start_picking(&mut self) {
        if self.waiting.is_some() {
            return self.notice(ICON_WARN, "Önce touchpad bulunmalı", Duration::from_millis(2500));
        }
        input::PICKING.store(true, Ordering::Relaxed);
        self.picking_until = Some(Instant::now() + PICK_TIME);
        self.notice(ICON_KEY, "Paneli açacak tuşa bas (Esc: vazgeç)", PICK_TIME);
    }

    fn picked(&mut self, vk: u16) {
        self.picking_until = None;
        let short = Duration::from_millis(2500);
        if vk == VK_ESCAPE.0 {
            return self.notice(ICON_KEY, "Vazgeçildi", Duration::from_secs(1));
        }
        let Some(t) = config::Trigger::from_vk(vk) else {
            return self.notice(ICON_WARN, "Bu tuş yazı yazarken gerekli, başka seç", short);
        };
        match config::save_trigger(t).and_then(|()| config::reload(&mut self.config_time)) {
            Ok(()) => {
                log!("yeni tuş: {}", t.name());
                tray(self.hwnd, NIM_MODIFY);
                self.notice(ICON_KEY, format!("Yeni tuş: {}", t.name()), short);
            }
            Err(e) => {
                log!("tuş kaydedilemedi: {e}");
                self.notice(ICON_WARN, "Kaydedilemedi", short);
            }
        }
    }

    fn gesture(&mut self, e: Event) {
        match e {
            Event::Begin(z) => {
                self.view.zone = Some(z);
                self.value = match z {
                    Zone::Volume => {
                        self.audio = actions::audio().ok();
                        self.audio.as_ref().and_then(|a| unsafe { a.GetMasterVolumeLevelScalar() }.ok()).map(|v| v * 100.0)
                    }
                    Zone::Brightness => actions::brightness().ok().map(f32::from),
                    // İlk adıma kadar gösterilecek bir şey yok; önceki hareketin göstergesi geri gelmesin.
                    Zone::Seek => {
                        self.view.pill = Pill::None;
                        return;
                    }
                    Zone::Buttons | Zone::Center => return,
                };
                match self.value {
                    Some(value) => self.show(Pill::Slider { zone: Some(z), value }),
                    None => self.show(Pill::Label { icon: "E783".into(), text: "Okunamadı".into() }),
                }
            }
            Event::Slide(z, d) => {
                let Some(old) = self.value else { return };
                let value = (old + d).clamp(0.0, 100.0);
                self.value = Some(value);
                if z == Zone::Volume {
                    if let Some(a) = &self.audio
                        && !actions::dry()
                    {
                        unsafe {
                            let _ = a.SetMasterVolumeLevelScalar(value / 100.0, std::ptr::null());
                            if d > 0.0 && a.GetMute().is_ok_and(|m| m.as_bool()) {
                                let _ = a.SetMute(false, std::ptr::null());
                            }
                        }
                    }
                } else if value.round() != old.round() {
                    let _ = self.brightness_tx.send(value.round() as u8);
                }
                self.show(Pill::Slider { zone: Some(z), value });
            }
            Event::Seek(d) => {
                actions::send_keys(&[if d > 0 { VK_RIGHT.0 } else { VK_LEFT.0 }]);
                self.show(Pill::Seek(d));
            }
            Event::Highlight(s) => self.show(Pill::Buttons(s)),
            Event::Fire(i) => self.fire(i),
            Event::End => self.view.zone = None,
        }
    }

    fn fire(&mut self, i: usize) {
        // Ayarlar tam bu sırada değişmiş olabilir.
        if let Some(b) = config::get().buton.get(i) {
            log!("buton {i} ({}){}", b.ad, if actions::dry() { " - deneme, gönderilmedi" } else { "" });
            self.press(b);
        }
    }

    fn press(&mut self, b: &config::Button) {
        let Ok(action) = Action::parse(&b.eylem) else { return };
        let mut text = b.ad.clone();
        if actions::dry() {
            text = format!("Deneme: {text}");
        } else if action == Action::Mute {
            let toggled = actions::audio().and_then(|a| unsafe {
                let mute = !a.GetMute()?.as_bool();
                a.SetMute(mute, std::ptr::null())?;
                Ok(mute)
            });
            text = match toggled {
                Ok(true) => "Sessiz",
                Ok(false) => "Ses açık",
                Err(_) => "Ses aygıtı yok",
            }
            .into();
        }
        if !action.run() {
            log!("açılamadı: {}", b.eylem);
            return self.notice(ICON_WARN, format!("Açılamadı: {}", b.ad), Duration::from_millis(2500));
        }
        self.show(Pill::Label { icon: b.ikon.clone(), text });
    }

    fn frame(&mut self) {
        // Butonlar parmak kalkana kadar, diğerleri son eylemden sonra bir süre görünür.
        let pinned = self.held && self.view.zone.is_some_and(|z| z != Zone::Center);
        let pill_on = pinned || Instant::now() < self.pill_until;
        let ease = |v: &mut f32, on: bool| {
            let target = if on { 1.0 } else { 0.0 };
            *v += (target - *v) * 0.28;
            if (target - *v).abs() < 0.02 {
                *v = target;
            }
        };
        let pad_on = self.held && (self.view.pad_alpha > 0.0 || self.view.finger.is_some() || self.held_since.elapsed() > PANEL_DELAY);
        ease(&mut self.view.pad_alpha, pad_on);
        ease(&mut self.view.pill_alpha, pill_on);

        if self.overlay.render(&self.view, &config::get()).is_err() || self.overlay.present(self.hwnd, &self.work).is_err() {
            // Aygıt kaybı (ör. GPU geçişi): yüzeyi yeniden kur.
            if let Ok(o) = Overlay::new(self.overlay.scale()) {
                self.overlay = o;
            }
        }
        unsafe {
            if !self.held && self.view.pad_alpha == 0.0 && self.view.pill_alpha == 0.0 {
                self.animating = false;
                self.view.pill = Pill::None;
                let _ = KillTimer(Some(self.hwnd), TIMER_FRAME);
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            } else {
                let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
        }
    }

    fn housekeeping(&mut self) {
        if self.waiting.is_some() {
            self.look_for_pad(touchpad::describe());
        }
        if self.picking_until.is_some_and(|t| Instant::now() > t) {
            self.picking_until = None;
            input::PICKING.store(false, Ordering::Relaxed);
        }
        let before = config::get().tus;
        let error = config::reload(&mut self.config_time).err();
        if let Some(e) = &error
            && error != self.config_error
        {
            log!("config.toml: {e}");
            self.notice(ICON_WARN, "config.toml hatalı", Duration::from_secs(4));
        }
        self.config_error = error;
        if config::get().tus != before {
            tray(self.hwnd, NIM_MODIFY);
        }
        if blocked_program_running() {
            unsafe { PostQuitMessage(0) };
        }
    }
}

fn blocked_program_running() -> bool {
    let c = config::get();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return false };
        let mut p = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snap, &mut p);
        let mut found = false;
        while more.is_ok() && !found {
            let end = p.szExeFile.iter().position(|ch| *ch == 0).unwrap_or(p.szExeFile.len());
            let name = String::from_utf16_lossy(&p.szExeFile[..end]);
            found = c.guvenlik.kapat.iter().any(|b| b.eq_ignore_ascii_case(&name));
            more = Process32NextW(snap, &mut p);
        }
        let _ = CloseHandle(snap);
        found
    }
}

/// 32x32 tepsi simgesi: turkuaz çerçeveli pad ve parmak noktası.
fn tray_icon() -> HICON {
    let mut px = vec![0u8; 32 * 32 * 4];
    for y in 0..32i32 {
        for x in 0..32i32 {
            let inside = (2..30).contains(&x) && (6..26).contains(&y);
            let border = inside && !((5..27).contains(&x) && (9..23).contains(&y));
            let dot = (x - 21).pow(2) + (y - 14).pow(2) <= 10;
            if border || dot {
                let i = ((y * 32 + x) * 4) as usize;
                px[i..i + 4].copy_from_slice(&[0xBB, 0xC5, 0x39, 0xFF]);
            }
        }
    }
    let mask = [0u8; 32 * 4];
    unsafe { CreateIcon(None, 32, 32, 1, 32, mask.as_ptr(), px.as_ptr()).unwrap_or_default() }
}

fn tray(hwnd: HWND, op: NOTIFY_ICON_MESSAGE) {
    let mut d = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, ..Default::default() };
    if op != NIM_DELETE {
        d.uFlags = NIF_TIP;
        let tip = format!("pad-kontrol ({}{})", config::get().tus.name(), if actions::dry() { ", DENEME" } else { "" });
        for (dst, src) in d.szTip.iter_mut().zip(tip.encode_utf16()) {
            *dst = src;
        }
    }
    if op == NIM_ADD {
        d.uFlags |= NIF_ICON | NIF_MESSAGE;
        d.uCallbackMessage = WM_TRAY;
        d.hIcon = tray_icon();
    }
    unsafe {
        let _ = Shell_NotifyIconW(op, &d);
    }
}

fn tray_menu(hwnd: HWND) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let key = HSTRING::from(format!("Paneli açan tuşu değiştir ({})", config::get().tus.name()));
        let _ = AppendMenuW(menu, MF_STRING, MENU_KEY, &key);
        let _ = AppendMenuW(menu, MF_STRING, MENU_CONFIG, w!("Ayarları aç"));
        let _ = AppendMenuW(menu, MF_STRING, MENU_EXIT, w!("Çıkış"));
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = SetForegroundWindow(hwnd);
        let pick = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, p.x, p.y, None, hwnd, None);
        let _ = DestroyMenu(menu);
        match pick.0 as usize {
            MENU_CONFIG => {
                actions::open("notepad.exe", &format!("\"{}\"", config::path().display()));
            }
            MENU_KEY => with(App::start_picking),
            MENU_EXIT => PostQuitMessage(0),
            _ => {}
        }
    }
}

/// Görev çubuğu (yeniden) oluşunca gelen mesaj; tepsi simgesi o zaman yeniden eklenmeli.
fn taskbar_created() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    *ID.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

unsafe extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_WAKE => with(App::drain),
        WM_TIMER if w.0 == TIMER_FRAME => with(App::frame),
        WM_TIMER if w.0 == TIMER_HOUSEKEEPING => with(App::housekeeping),
        WM_TRAY if matches!(l.0 as u32, WM_RBUTTONUP | WM_LBUTTONUP) => tray_menu(h),
        WM_CLOSE => unsafe { PostQuitMessage(0) },
        _ if m == taskbar_created() => tray(h, NIM_ADD),
        _ => return unsafe { DefWindowProcW(h, m, w, l) },
    }
    LRESULT(0)
}

fn preview(dir: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    let o = Overlay::new(1.5)?;
    let base = View { pad_alpha: 1.0, pill_alpha: 1.0, ..Default::default() };
    let shots = [
        ("1-ses", View { finger: Some((0.94, 0.4)), zone: Some(Zone::Volume), pill: Pill::Slider { zone: Some(Zone::Volume), value: 71.0 }, ..base.clone() }),
        ("2-parlaklik", View { finger: Some((0.06, 0.6)), zone: Some(Zone::Brightness), pill: Pill::Slider { zone: Some(Zone::Brightness), value: 50.0 }, ..base.clone() }),
        ("3-butonlar", View { finger: Some((0.3, 0.1)), zone: Some(Zone::Buttons), pill: Pill::Buttons(Some(1)), ..base.clone() }),
        ("4-sarma", View { finger: Some((0.6, 0.92)), zone: Some(Zone::Seek), pill: Pill::Seek(1), ..base.clone() }),
        ("5-etiket", View { pad_alpha: 0.0, pill: Pill::Label { icon: "E722".into(), text: "Ekran al".into() }, ..base.clone() }),
        ("6-bos", base),
    ];
    for (name, v) in shots {
        o.render(&v, &config::get())?;
        o.save_bmp(&dir.join(format!("{name}.bmp")), [0x60, 0x48, 0x38])?;
    }
    Ok(())
}

fn run() -> Result<(), String> {
    let err = |e: windows::core::Error| e.to_string();
    let mut config_time = None;
    config::reload(&mut config_time).map_err(|e| format!("config.toml okunamadı:\n{e}"))?;
    log::init();
    if blocked_program_running() {
        return Ok(());
    }
    unsafe {
        let inst = GetModuleHandleW(None).map_err(err)?;
        let class = w!("PadKontrol");
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: inst.into(), lpszClassName: class, ..Default::default() });
        let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let hwnd = CreateWindowExW(style, class, class, WS_POPUP, 0, 0, 1, 1, None, None, Some(inst.into()), None).map_err(err)?;
        // Gösterge ekran görüntülerine girmesin.
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);

        let (tx, rx) = channel();
        let (work, scale) = overlay::screen();
        APP.set(Some(App {
            hwnd,
            overlay: Overlay::new(scale).map_err(err)?,
            work,
            rx,
            brightness_tx: actions::brightness_worker(),
            audio: None,
            view: View::default(),
            held: false,
            held_since: Instant::now(),
            value: None,
            pill_until: Instant::now(),
            animating: false,
            config_time,
            picking_until: None,
            waiting: Some(tx),
            started: Instant::now(),
            pad_warned: false,
            failed: None,
            config_error: None,
        }));
        with(|a| a.look_for_pad(touchpad::describe()));
        SetTimer(Some(hwnd), TIMER_HOUSEKEEPING, 2000, None);
        tray(hwnd, NIM_ADD);

        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        tray(hwnd, NIM_DELETE);
        APP.take().and_then(|a| a.failed).map_or(Ok(()), Err)
    }
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let args: Vec<String> = std::env::args().collect();
    if args.len() == 3 && args[1] == "--onizleme" {
        if let Err(e) = preview(std::path::Path::new(&args[2])) {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return;
    }
    actions::DRY.store(args.iter().any(|a| a == "--deneme"), Ordering::Relaxed);
    input::ACCEPT_INJECTED.store(args.iter().any(|a| a == "--test-girdi"), Ordering::Relaxed);
    let _single = unsafe { CreateMutexW(None, false, w!("Local\\pad-kontrol")) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return;
    }
    if let Err(e) = run() {
        unsafe { MessageBoxW(None, &HSTRING::from(e), w!("pad-kontrol"), MB_ICONERROR) };
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(pill: Pill) -> App {
        App {
            hwnd: HWND::default(),
            overlay: Overlay::new(1.0).unwrap(),
            work: RECT::default(),
            rx: channel().1,
            brightness_tx: channel().0,
            audio: None,
            view: View { pill, ..Default::default() },
            held: true,
            held_since: Instant::now(),
            value: None,
            pill_until: Instant::now(),
            animating: false,
            config_time: None,
            picking_until: None,
            waiting: None,
            started: Instant::now(),
            pad_warned: false,
            failed: None,
            config_error: None,
        }
    }

    #[test]
    fn sarma_baslayinca_eski_ses_cubugu_kalkar() {
        let mut a = app(Pill::Slider { zone: Some(Zone::Volume), value: 71.0 });
        a.gesture(Event::Begin(Zone::Seek));
        assert!(matches!(a.view.pill, Pill::None));
    }

    #[test]
    fn ortaya_dokunmak_son_bilgiyi_silmez() {
        let mut a = app(Pill::Label { icon: "E722".into(), text: "Ekran al".into() });
        a.gesture(Event::Begin(Zone::Center));
        assert!(matches!(a.view.pill, Pill::Label { .. }));
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetErrorMode(mode: u32) -> u32;
    }

    /// Test exe'si asıl exe ile aynı bağlayıcı ayarlarıyla derlenir (.cargo/config.toml).
    #[test]
    fn exe_yanindaki_sahte_dll_yuklenmez() {
        let dir = std::env::temp_dir().join(format!("pad-kontrol-dll-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("deneme.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        for dll in ["hid.dll", "d2d1.dll", "dwrite.dll"] {
            std::fs::write(dir.join(dll), "sahte").unwrap();
        }
        // Bozuk DLL uyarı penceresi açıp testi bekletmesin.
        unsafe { SetErrorMode(0x8003) };
        let status = std::process::Command::new(&exe).arg("--list").stdout(std::process::Stdio::null()).status();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(status.unwrap().success());
    }

    #[test]
    fn gosterge_bulundugu_ekranin_olcegine_uyar() {
        let mut a = app(Pill::None);
        a.overlay = Overlay::new(3.75).unwrap();
        a.retarget();
        assert_eq!(a.overlay.scale(), overlay::screen().1);
    }

    #[test]
    fn touchpad_yoksa_kapanmaz_bekler() {
        let mut a = app(Pill::None);
        a.waiting = Some(channel().0);
        a.look_for_pad(vec![]);
        assert!(matches!(a.view.pill, Pill::None), "hemen uyarmamalı");
        a.started = Instant::now().checked_sub(PAD_PATIENCE * 2).unwrap();
        a.look_for_pad(vec![]);
        assert!(a.failed.is_none());
        assert!(a.waiting.is_some());
        assert!(matches!(a.view.pill, Pill::Label { .. }), "bir kez haber vermeli");
    }

    #[test]
    fn acilamayan_program_ekranda_soylenir() {
        let mut a = app(Pill::None);
        a.press(&config::Button { ad: "Deneme".into(), ikon: "E70B".into(), eylem: "ac:pad-kontrol-olmayan-program.exe".into() });
        assert!(matches!(&a.view.pill, Pill::Label { icon, .. } if icon == ICON_WARN));
    }
}
