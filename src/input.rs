//! Klavye/fare hook'ları ve touchpad raporları. Kendi thread'inde çalışır,
//! böylece çizim gecikmesi sistemin girdisini yavaşlatmaz.

use crate::{
    actions::{self, MARK},
    config,
    contacts::Touch,
    keys::{Key, Keys, Mode, Verdict},
    log,
    mouse::{Clicks, Input, Pad},
    touchpad::Touchpad,
    zones::{Event, Gesture},
};
use std::{
    cell::RefCell,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*,
        Security::TOKEN_QUERY,
        System::{LibraryLoader::GetModuleHandleW, StationsAndDesktops::*, Threading::*},
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::{Result, w},
};

pub enum Msg {
    Hold(bool),
    Finger(Option<(f32, f32)>),
    Gesture(Event),
    Quit,
    /// Tuş seçme modunda basılan tuş.
    Picked(u16),
}

pub const WM_WAKE: u32 = WM_APP + 1;

/// Otomatik denemeler için: yazılımın ürettiği tuşları da gerçek say.
pub static ACCEPT_INJECTED: AtomicBool = AtomicBool::new(false);

/// Açıkken basılan ilk tuş panelin yeni tuşu olarak arayüze bildirilir.
pub static PICKING: AtomicBool = AtomicBool::new(false);

/// Hook'lar ara ara yenilenir, iki sebeple:
/// - AutoHotkey yeniden başlarsa sıranın önüne geçer ve Caps'i bizden gizler.
/// - Yoğun yükte (ör. oturum açılışı) Windows geç cevap veren hook'u sessizce kaldırabilir.
const REHOOK: Duration = Duration::from_secs(5);

struct State {
    ui: isize,
    tx: Sender<Msg>,
    pad: Touchpad,
    gesture: Gesture,
    keys: Keys,
    /// Arayüze bildirilen son durum.
    held: bool,
    start: Instant,
    clicks: Clicks,
    hooks: [Option<HHOOK>; 2],
    hooked_at: Instant,
}

thread_local!(static STATE: RefCell<Option<State>> = const { RefCell::new(None) });

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

impl State {
    fn new(ui: isize, tx: Sender<Msg>) -> State {
        State {
            ui,
            tx,
            pad: Touchpad::default(),
            gesture: Gesture::default(),
            keys: Keys::default(),
            held: false,
            start: Instant::now(),
            clicks: Clicks::default(),
            hooks: [None; 2],
            hooked_at: Instant::now(),
        }
    }

    fn post(&self, m: Msg) {
        if self.tx.send(m).is_ok() {
            unsafe {
                let _ = PostMessageW(Some(HWND(self.ui as _)), WM_WAKE, WPARAM(0), LPARAM(0));
            }
        }
    }

    /// Yeni hook'lar eskilerinden önce kurulur, arada boşluk kalmaz.
    fn rehook(&mut self) -> Result<()> {
        self.hooked_at = Instant::now();
        let kinds: [(WINDOWS_HOOK_ID, HOOKPROC); 2] = [(WH_KEYBOARD_LL, Some(keyboard)), (WH_MOUSE_LL, Some(mouse))];
        for (slot, (id, f)) in self.hooks.iter_mut().zip(kinds) {
            unsafe {
                let new = SetWindowsHookExW(id, f, Some(GetModuleHandleW(None)?.into()), 0)?;
                if let Some(old) = slot.replace(new) {
                    let _ = UnhookWindowsHookEx(old);
                }
            }
        }
        Ok(())
    }

    /// Tuş durumundaki değişikliği harekete ve arayüze yansıtır.
    fn sync(&mut self) {
        let held = self.keys.mode() == Mode::Pad;
        if held == self.held {
            return;
        }
        self.held = held;
        self.gesture.reset();
        self.clicks.reset_finger();
        if held {
            self.pad.ignore_current();
        }
        let why = match self.keys.mode() {
            Mode::Pad => "açıldı",
            Mode::Chord => "kapandı (başka tuşa basıldı)",
            Mode::Idle | Mode::Plain => "kapandı",
        };
        log!("panel {why}");
        self.post(Msg::Hold(held));
    }

    /// Panel açıkken gelen her touchpad raporunda çağrılır.
    fn touched(&mut self, touches: Vec<Touch>) {
        // Avuç içi ve tuştan önce duran parmak da rapor üretir; onlar kısa basışı bozmasın.
        if !touches.is_empty() {
            self.keys.mark_used();
        }
        let c = config::get();
        for t in touches {
            self.clicks.finger(matches!(t, Touch::At(..)), self.start.elapsed());
            self.post(Msg::Finger(if let Touch::At(x, y) = t { Some((x, y)) } else { None }));
            for e in self.gesture.update(t, &c) {
                if !matches!(e, Event::Slide(..)) {
                    log!("{e:?} {t:?}");
                }
                self.post(Msg::Gesture(e));
            }
        }
    }
}

fn other_modifier_down(trigger: VIRTUAL_KEY) -> bool {
    let all = [VK_SHIFT, VK_LCONTROL, VK_RCONTROL, VK_MENU, VK_LWIN, VK_RWIN];
    all.iter().filter(|k| **k != trigger).any(|k| unsafe { GetAsyncKeyState(k.0 as i32) } < 0)
}

/// Hook'lar şu an tuşları göremiyor olabilir mi? Kilit ve UAC ekranında, bir de yönetici
/// olarak çalışan pencere öndeyken Windows olayları bize iletmez.
fn blind() -> bool {
    unsafe {
        let Ok(desktop) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS) else { return true };
        let _ = CloseDesktop(desktop);
        let mut pid = 0;
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
        pid != 0 && above_us(pid)
    }
}

/// Süreç bizden yüksek yetkiyle mi çalışıyor? Öyleyse Windows yetki bilgisini okutmaz.
fn above_us(pid: u32) -> bool {
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return true };
        let mut token = HANDLE::default();
        let denied = OpenProcessToken(process, TOKEN_QUERY, &mut token).is_err();
        let _ = CloseHandle(process);
        if !denied {
            let _ = CloseHandle(token);
        }
        denied
    }
}

/// Kendi gönderdiğimiz ve başka programların ürettiği girdilere karışılmaz.
fn foreign(extra: usize, injected: bool) -> bool {
    extra == MARK || (injected && !ACCEPT_INJECTED.load(Ordering::Relaxed))
}

unsafe extern "system" fn keyboard(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    let next = || unsafe { CallNextHookEx(None, code, w, l) };
    if code < 0 {
        return next();
    }
    let e = unsafe { &*(l.0 as *const KBDLLHOOKSTRUCT) };
    if foreign(e.dwExtraInfo, e.flags.contains(LLKHF_INJECTED)) {
        return next();
    }
    let down = matches!(w.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
    let vk = VIRTUAL_KEY(e.vkCode as u16);
    if down && PICKING.swap(false, Ordering::Relaxed) {
        with(|s| s.post(Msg::Picked(vk.0)));
        return LRESULT(1);
    }
    let c = config::get();
    let (trigger, kind) = (VIRTUAL_KEY(c.tus.0), c.kind());
    let key = match vk {
        _ if vk == trigger => Key::Trigger,
        VK_LCONTROL | VK_RCONTROL | VK_LSHIFT | VK_RSHIFT | VK_LMENU | VK_RMENU | VK_LWIN | VK_RWIN | VK_CAPITAL => Key::Modifier,
        VK_ESCAPE => Key::Esc,
        _ => Key::Other(vk.0),
    };
    let verdict = with(|s| {
        let other = key == Key::Trigger && down && s.keys.mode() == Mode::Idle && other_modifier_down(trigger);
        let v = s.keys.event(key, down, other, kind, s.start.elapsed());
        s.sync();
        if v == Verdict::Quit {
            log!("acil çıkış");
            s.post(Msg::Quit);
        }
        v
    });
    match verdict {
        // Deneme modunda klavyeye hiç dokunulmaz.
        _ if actions::dry() => next(),
        None | Some(Verdict::Pass) => next(),
        Some(Verdict::Swallow | Verdict::Quit) => LRESULT(1),
        Some(Verdict::Chord(vk)) => {
            actions::send_keys(&[trigger.0, vk]);
            LRESULT(1)
        }
        Some(Verdict::Tap) => {
            actions::send_keys(&[trigger.0]);
            next()
        }
    }
}

unsafe extern "system" fn mouse(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    let next = || unsafe { CallNextHookEx(None, code, w, l) };
    if code < 0 {
        return next();
    }
    let e = unsafe { &*(l.0 as *const MSLLHOOKSTRUCT) };
    if foreign(e.dwExtraInfo, e.flags & LLMHF_INJECTED != 0) {
        return next();
    }
    let input = match w.0 as u32 {
        WM_MOUSEMOVE => Input::Move,
        WM_LBUTTONDOWN => Input::Down(1),
        WM_RBUTTONDOWN => Input::Down(2),
        WM_MBUTTONDOWN => Input::Down(4),
        WM_LBUTTONUP => Input::Up(1),
        WM_RBUTTONUP => Input::Up(2),
        WM_MBUTTONUP => Input::Up(4),
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => Input::Wheel,
        _ => Input::Other,
    };
    let swallow = with(|s| {
        let now = s.start.elapsed();
        let pad = Pad { open: s.held, touching: s.pad.touching(), quiet: s.pad.quiet() };
        s.clicks.swallow(input, pad, now)
    });
    if swallow == Some(true) { LRESULT(1) } else { next() }
}

unsafe extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_INPUT => {
            with(|s| {
                // Panel kapalıyken de okunur: tuşa basıldığında pad'de ne durduğunu bilmek için.
                let touches = s.pad.read(l);
                if s.held {
                    s.touched(touches);
                }
            });
        }
        WM_TIMER => {
            with(|s| {
                if s.keys.mode() == Mode::Chord && blind() {
                    s.keys.mark_blind();
                }
                s.keys.expire(s.start.elapsed());
                s.sync();
                if matches!(s.keys.mode(), Mode::Idle | Mode::Plain) && s.hooked_at.elapsed() > REHOOK {
                    let _ = s.rehook();
                }
            });
        }
        _ => {}
    }
    unsafe { DefWindowProcW(h, m, w, l) }
}

fn setup() -> Result<()> {
    unsafe {
        let inst = GetModuleHandleW(None)?;
        let class = w!("PadKontrolInput");
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: inst.into(), lpszClassName: class, ..Default::default() });
        let h = CreateWindowExW(WINDOW_EX_STYLE(0), class, class, WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(inst.into()), None)?;
        Touchpad::register(h)?;
        with(|s| s.rehook()).unwrap_or(Ok(()))?;
        SetTimer(Some(h), 1, 500, None);
        Ok(())
    }
}

/// Girdi thread'ini başlatır; kurulum sonucu dönene kadar bekler.
pub fn start(ui: HWND, tx: Sender<Msg>) -> std::result::Result<(), String> {
    let ui = ui.0 as isize;
    let (ready, wait) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        STATE.set(Some(State::new(ui, tx)));
        let r = setup().map_err(|e| e.to_string());
        let ok = r.is_ok();
        let _ = ready.send(r);
        let mut m = MSG::default();
        while ok && unsafe { GetMessageW(&mut m, None, 0, 0) }.0 > 0 {
            unsafe { DispatchMessageW(&m) };
        }
    });
    wait.recv().map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::Kind;

    /// Caps Lock gibi bir tuşa basılır, pad'den raporlar gelir, tuş 100 ms sonra bırakılır.
    fn short_press(touches: Vec<Touch>) -> Verdict {
        let mut s = State::new(0, std::sync::mpsc::channel().0);
        s.keys.event(Key::Trigger, true, false, Kind::Tap, Duration::ZERO);
        s.touched(touches);
        s.keys.event(Key::Trigger, false, false, Kind::Tap, Duration::from_millis(100))
    }

    #[test]
    fn pad_uzerinde_duran_avuc_kisa_basisi_yutmaz() {
        // Avuç içi ve tuştan önce duran parmak rapor üretir ama dokunuş sayılmaz.
        assert_eq!(short_press(vec![]), Verdict::Tap);
    }

    /// Hook'u sisteme olay göndermeden, doğrudan çağırır.
    fn hook_swallows(msg: u32) -> bool {
        let e = MSLLHOOKSTRUCT::default();
        unsafe { mouse(0, WPARAM(msg as usize), LPARAM(&e as *const _ as isize)) }.0 == 1
    }

    #[test]
    fn fare_hooku_yalniz_dokunus_tiklamasini_yutar() {
        STATE.set(Some(State::new(0, std::sync::mpsc::channel().0)));
        for msg in [WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_MOUSEWHEEL] {
            assert!(!hook_swallows(msg), "gerçek fare olayı {msg:#x} yutuldu");
        }
        with(|s| s.touched(vec![Touch::At(0.5, 0.5), Touch::Lifted]));
        assert!(hook_swallows(WM_LBUTTONDOWN));
        assert!(hook_swallows(WM_LBUTTONUP));
        assert!(!hook_swallows(WM_LBUTTONDOWN), "aynı dokunuş ikinci tıklamayı yutmamalı");
        STATE.set(None);
    }

    #[test]
    fn kendi_yetkimizdeki_surec_yuksek_sayilmaz() {
        assert!(!above_us(std::process::id()));
    }

    #[test]
    fn parmak_pade_degerse_kisa_basis_tusun_isini_yapmaz() {
        assert_eq!(short_press(vec![Touch::At(0.5, 0.5)]), Verdict::Pass);
    }
}
