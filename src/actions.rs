//! Ses, parlaklık, kısayol ve program açma.

use std::{
    mem::size_of,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
    },
};
use windows::{
    Win32::{
        Foundation::*,
        Media::Audio::{Endpoints::IAudioEndpointVolume, *},
        Storage::FileSystem::*,
        System::{Com::*, IO::DeviceIoControl},
        UI::{Input::KeyboardAndMouse::*, Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    core::{HSTRING, PCWSTR, Result, w},
};

/// Gönderdiğimiz tuşların işareti. AutoHotkey'in kendi ürettiği girdilere koyduğu değer
/// (KEY_IGNORE_LEVEL(0)): bunu taşıyan tuşlar AutoHotkey kısayollarını tetiklemez. Yoksa Caps
/// basılıyken gönderdiğimiz sol ok "Caps + Sol", Win+D ise "Caps + D" kısayolunu çalıştırırdı.
pub const MARK: usize = 0xFFC3_D44D;

/// Deneme modu: hiçbir tuş, ses veya parlaklık komutu gönderilmez.
pub static DRY: AtomicBool = AtomicBool::new(false);

pub fn dry() -> bool {
    DRY.load(Ordering::Relaxed)
}

#[derive(Clone, PartialEq, Debug)]
pub enum Action {
    Mute,
    Keys(Vec<u16>),
    Run(String),
}

impl Action {
    pub fn parse(s: &str) -> std::result::Result<Action, String> {
        if let Some(p) = s.strip_prefix("ac:") {
            return if p.trim().is_empty() { Err("ac: sonrasına program yaz".into()) } else { Ok(Action::Run(p.trim().into())) };
        }
        let key = |k: VIRTUAL_KEY| Ok(Action::Keys(vec![k.0]));
        match s {
            "sessiz" => Ok(Action::Mute),
            "oynat" => key(VK_MEDIA_PLAY_PAUSE),
            "sonraki" => key(VK_MEDIA_NEXT_TRACK),
            "onceki" => key(VK_MEDIA_PREV_TRACK),
            _ => s.split('+').map(|k| vk(k.trim()).ok_or_else(|| format!("bilinmeyen tuş \"{k}\" ({s})"))).collect::<std::result::Result<_, _>>().map(Action::Keys),
        }
    }

    pub fn run(&self) {
        if dry() {
            return;
        }
        match self {
            Action::Mute => {}
            Action::Keys(k) => send_keys(k),
            Action::Run(p) => unsafe {
                ShellExecuteW(None, w!("open"), &HSTRING::from(p.as_str()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
            },
        }
    }
}

fn vk(name: &str) -> Option<u16> {
    let n = name.to_ascii_lowercase();
    Some(match n.as_str() {
        "win" => VK_LWIN.0,
        "ctrl" => VK_LCONTROL.0,
        "alt" => VK_LMENU.0,
        "shift" => VK_LSHIFT.0,
        "tab" => VK_TAB.0,
        "esc" => VK_ESCAPE.0,
        "enter" => VK_RETURN.0,
        "space" => VK_SPACE.0,
        "delete" => VK_DELETE.0,
        "home" => VK_HOME.0,
        "end" => VK_END.0,
        "sol" => VK_LEFT.0,
        "sag" => VK_RIGHT.0,
        "yukari" => VK_UP.0,
        "asagi" => VK_DOWN.0,
        "printscreen" => VK_SNAPSHOT.0,
        _ => {
            if let [c] = n.as_bytes()
                && c.is_ascii_alphanumeric()
            {
                return Some(c.to_ascii_uppercase() as u16);
            }
            let f: u16 = n.strip_prefix('f')?.parse().ok()?;
            return (1..=24).contains(&f).then(|| VK_F1.0 + f - 1);
        }
    })
}

fn key_input(vk: u16, up: bool) -> INPUT {
    let k = VIRTUAL_KEY(vk);
    let mut flags = KEYBD_EVENT_FLAGS(0);
    let extended = [VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN, VK_HOME, VK_END, VK_DELETE, VK_LWIN, VK_RCONTROL, VK_SNAPSHOT, VK_APPS, VK_INSERT, VK_PRIOR, VK_NEXT];
    if extended.contains(&k) || (VK_VOLUME_MUTE.0..=VK_MEDIA_PLAY_PAUSE.0).contains(&vk) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: k, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: MARK } } }
}

/// Yalnızca bas-bırak çiftleri içeren tam paketlerle çağrılmalı.
fn send(inputs: &[INPUT]) {
    if dry() {
        return;
    }
    unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
}

/// Tuşlara sırayla basar, ters sırayla bırakır.
pub fn send_keys(keys: &[u16]) {
    let mut v: Vec<_> = keys.iter().map(|k| key_input(*k, false)).collect();
    v.extend(keys.iter().rev().map(|k| key_input(*k, true)));
    send(&v);
}

/// O anki varsayılan ses çıkışı.
pub fn audio() -> Result<IAudioEndpointVolume> {
    unsafe {
        let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        e.GetDefaultAudioEndpoint(eRender, eMultimedia)?.Activate(CLSCTX_ALL, None)
    }
}

const IOCTL_QUERY_BRIGHTNESS: u32 = 0x23_0498;
const IOCTL_SET_BRIGHTNESS: u32 = 0x23_049C;

fn lcd() -> Result<HANDLE> {
    unsafe {
        CreateFileW(w!("\\\\.\\LCD"), GENERIC_READ.0 | GENERIC_WRITE.0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None)
    }
}

pub fn brightness() -> Result<u8> {
    unsafe {
        let h = lcd()?;
        // { politika, prizdeki değer, pildeki değer }
        let mut b = [0u8; 3];
        let mut n = 0;
        let r = DeviceIoControl(h, IOCTL_QUERY_BRIGHTNESS, None, 0, Some(b.as_mut_ptr() as _), 3, Some(&mut n), None);
        let _ = CloseHandle(h);
        r?;
        Ok(if b[0] == 1 { b[1] } else { b[2] })
    }
}

fn set_brightness(v: u8) -> Result<()> {
    if dry() {
        return Ok(());
    }
    unsafe {
        let h = lcd()?;
        let b = [3u8, v, v];
        let mut n = 0;
        let r = DeviceIoControl(h, IOCTL_SET_BRIGHTNESS, Some(b.as_ptr() as _), 3, None, 0, Some(&mut n), None);
        let _ = CloseHandle(h);
        r
    }
}

/// Parlaklık çağrısı yavaş olabildiği için ayrı thread'de, yalnızca son değeri uygular.
pub fn brightness_worker() -> Sender<u8> {
    let (tx, rx) = mpsc::channel::<u8>();
    std::thread::spawn(move || {
        while let Ok(mut v) = rx.recv() {
            while let Ok(newer) = rx.try_recv() {
                v = newer;
            }
            let _ = set_brightness(v);
        }
    });
    tx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kisayol_cozulur() {
        assert_eq!(Action::parse("win+shift+s"), Ok(Action::Keys(vec![VK_LWIN.0, VK_LSHIFT.0, b'S' as u16])));
        assert_eq!(Action::parse("f5"), Ok(Action::Keys(vec![VK_F5.0])));
        assert_eq!(Action::parse("ac:notepad.exe"), Ok(Action::Run("notepad.exe".into())));
    }

    #[test]
    fn bozuk_eylem_hata_verir() {
        for s in ["", "ac:", "win+", "f99", "ş"] {
            assert!(Action::parse(s).is_err(), "{s}");
        }
    }
}
