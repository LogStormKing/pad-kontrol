//! Klavye/fare hook'ları ve touchpad raporları. Kendi thread'inde çalışır,
//! böylece çizim gecikmesi sistemin girdisini yavaşlatmaz.

use crate::{
    actions::{self, MARK},
    config,
    contacts::Touch,
    keys::{Key, Keys, Mode, Verdict},
    log,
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
        System::LibraryLoader::GetModuleHandleW,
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

/// Dokunuşla yapılan tıklama, parmak kalktıktan biraz sonra gelir.
const TAP_GRACE: Duration = Duration::from_millis(350);

struct State {
    ui: isize,
    tx: Sender<Msg>,
    pad: Touchpad,
    gesture: Gesture,
    keys: Keys,
    /// Arayüze bildirilen son durum.
    held: bool,
    start: Instant,
    last_touch: Option<Instant>,
    swallowed_buttons: u8,
    hooks: [Option<HHOOK>; 2],
    hooked_at: Instant,
}

thread_local!(static STATE: RefCell<Option<State>> = const { RefCell::new(None) });

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

impl State {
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
}

fn other_modifier_down(trigger: VIRTUAL_KEY) -> bool {
    let all = [VK_SHIFT, VK_LCONTROL, VK_RCONTROL, VK_MENU, VK_LWIN, VK_RWIN];
    all.iter().filter(|k| **k != trigger).any(|k| unsafe { GetAsyncKeyState(k.0 as i32) } < 0)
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
    let swallow = with(|s| {
        let recent = s.last_touch.is_some_and(|t| t.elapsed() < TAP_GRACE);
        let bit = match w.0 as u32 {
            WM_LBUTTONDOWN | WM_LBUTTONUP => 1,
            WM_RBUTTONDOWN | WM_RBUTTONUP => 2,
            WM_MBUTTONDOWN | WM_MBUTTONUP => 4,
            _ => 0,
        };
        match w.0 as u32 {
            WM_MOUSEMOVE => s.held && s.pad.touching(),
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                if recent {
                    s.swallowed_buttons |= bit;
                } else {
                    s.swallowed_buttons &= !bit;
                }
                recent
            }
            WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
                let ours = s.swallowed_buttons & bit != 0;
                s.swallowed_buttons &= !bit;
                ours
            }
            _ => false,
        }
    });
    if swallow == Some(true) { LRESULT(1) } else { next() }
}

unsafe extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_INPUT => {
            with(|s| {
                // Panel kapalıyken de okunur: tuşa basıldığında pad'de ne durduğunu bilmek için.
                let touches = s.pad.read(l);
                if !s.held {
                    return;
                }
                s.last_touch = Some(Instant::now());
                s.keys.mark_used();
                let c = config::get();
                for t in touches {
                    s.post(Msg::Finger(if let Touch::At(x, y) = t { Some((x, y)) } else { None }));
                    for e in s.gesture.update(t, &c) {
                        if !matches!(e, Event::Slide(..)) {
                            log!("{e:?} {t:?}");
                        }
                        s.post(Msg::Gesture(e));
                    }
                }
            });
        }
        WM_TIMER => {
            with(|s| {
                s.keys.expire(s.start.elapsed());
                s.sync();
                if s.keys.mode() == Mode::Idle && s.hooked_at.elapsed() > REHOOK {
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
        STATE.set(Some(State {
            ui,
            tx,
            pad: Touchpad::default(),
            gesture: Gesture::default(),
            keys: Keys::default(),
            held: false,
            start: Instant::now(),
            last_touch: None,
            swallowed_buttons: 0,
            hooks: [None; 2],
            hooked_at: Instant::now(),
        }));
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
