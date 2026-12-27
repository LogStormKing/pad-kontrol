use crate::{actions::Action, keys::Kind};
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, RwLock},
    time::SystemTime,
};

pub const DEFAULT: &str = include_str!("../varsayilan.toml");

/// Paneli açabilen tuşlar: (config'teki ad, ekrandaki ad, sanal tuş kodu).
/// Yazı yazarken gereken tuşlar bilerek yok. AltGr de yok: Windows onu Ctrl+Alt olarak iletir.
const TRIGGERS: [(&str, &str, u16); 10] = [
    ("sag-ctrl", "Sağ Ctrl", 0xA3),
    ("caps", "Caps Lock", CAPS),
    ("sag-shift", "Sağ Shift", 0xA1),
    ("menu", "Menü", 0x5D),
    ("scroll", "Scroll Lock", 0x91),
    ("insert", "Insert", 0x2D),
    ("home", "Home", 0x24),
    ("end", "End", 0x23),
    ("pageup", "Page Up", 0x21),
    ("pagedown", "Page Down", 0x22),
];
const CAPS: u16 = 0x14;
const F1: u16 = 0x70;

/// Paneli açan tuş.
#[derive(Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(try_from = "String")]
pub struct Trigger(pub u16);

impl Trigger {
    /// Tuş paneli açmak için uygunsa.
    pub fn from_vk(vk: u16) -> Option<Trigger> {
        (TRIGGERS.iter().any(|t| t.2 == vk) || (F1..F1 + 24).contains(&vk)).then_some(Trigger(vk))
    }

    pub fn id(self) -> String {
        TRIGGERS.iter().find(|t| t.2 == self.0).map_or_else(|| format!("f{}", self.0 - F1 + 1), |t| t.0.into())
    }

    pub fn name(self) -> String {
        TRIGGERS.iter().find(|t| t.2 == self.0).map_or_else(|| format!("F{}", self.0 - F1 + 1), |t| t.1.into())
    }
}

impl TryFrom<String> for Trigger {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        if let Some(t) = TRIGGERS.iter().find(|t| t.0 == s) {
            return Ok(Trigger(t.2));
        }
        let f = s.strip_prefix('f').and_then(|n| n.parse::<u16>().ok()).filter(|n| (1..=24).contains(n));
        f.map(|n| Trigger(F1 + n - 1)).ok_or_else(|| {
            let names: Vec<_> = TRIGGERS.iter().map(|t| t.0).collect();
            format!("bilinmeyen tuş \"{s}\". Seçenekler: {}, f1-f24", names.join(", "))
        })
    }
}

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub tus: Trigger,
    /// Caps Lock'u başka bir program (AutoHotkey) yönetiyor.
    #[serde(default)]
    pub caps_baska_programda: bool,
    pub kenar: Edges,
    pub his: Feel,
    pub renk: Colors,
    pub buton: Vec<Button>,
    pub guvenlik: Safety,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Edges {
    pub sol: f32,
    pub sag: f32,
    pub ust: f32,
    pub alt: f32,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Feel {
    pub ses: f32,
    pub parlaklik: f32,
    pub sarma_adimi: u32,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Colors {
    pub ses: String,
    pub parlaklik: String,
    pub sarma: String,
    pub butonlar: String,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Button {
    pub ad: String,
    pub ikon: String,
    pub eylem: String,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Safety {
    pub kapat: Vec<String>,
}

impl Config {
    pub fn kind(&self) -> Kind {
        match self.tus.0 {
            CAPS if self.caps_baska_programda => Kind::Watched,
            0xA1 | 0xA3 => Kind::Modifier,
            _ => Kind::Tap,
        }
    }
}

/// `tus` ayarını değiştirir, dosyanın geri kalanına (yorumlar ve satır sonları dahil) dokunmaz.
fn with_trigger(text: &str, t: Trigger) -> String {
    let set = format!("tus = \"{}\"", t.id());
    let is_key = |l: &str| l.trim_start().strip_prefix("tus").is_some_and(|r| r.trim_start().starts_with('='));
    let mut out = String::new();
    let mut lines = text.split_inclusive('\n');
    for l in lines.by_ref() {
        if !is_key(l) {
            out += l;
            continue;
        }
        let end = l.trim_end().len();
        out += &set;
        if let Some(note) = l[..end].find('#') {
            out.push(' ');
            out += &l[note..end];
        }
        out += &l[end..];
        out.extend(lines);
        return out;
    }
    format!("{set}\n{out}")
}

/// Yeni tuşu config.toml'a yazar; dosya bir sonraki kontrolde yeniden okunur.
pub fn save_trigger(t: Trigger) -> Result<(), String> {
    let p = path();
    let text = std::fs::read_to_string(&p).map_err(|e| e.to_string())?;
    let new = with_trigger(text.trim_start_matches('\u{feff}'), t);
    parse(&new)?;
    std::fs::write(&p, new).map_err(|e| e.to_string())
}

pub fn color(hex: &str) -> Option<u32> {
    let h = hex.strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    u32::from_str_radix(h, 16).ok()
}

pub fn parse(text: &str) -> Result<Config, String> {
    let c: Config = toml::from_str(text).map_err(|e| e.to_string())?;
    for (name, v) in [("sol", c.kenar.sol), ("sag", c.kenar.sag), ("ust", c.kenar.ust), ("alt", c.kenar.alt)] {
        if !(0.0..=0.4).contains(&v) {
            return Err(format!("kenar.{name} 0 ile 0.4 arasında olmalı"));
        }
    }
    if !(1..=8).contains(&c.buton.len()) {
        return Err("1 ile 8 arasında buton olmalı".into());
    }
    for (name, v) in [("ses", c.his.ses), ("parlaklik", c.his.parlaklik)] {
        if !(1.0..=1000.0).contains(&v) {
            return Err(format!("his.{name} 1 ile 1000 arasında olmalı"));
        }
    }
    if !(1..=200).contains(&c.his.sarma_adimi) {
        return Err("his.sarma_adimi 1 ile 200 arasında olmalı".into());
    }
    for h in [&c.renk.ses, &c.renk.parlaklik, &c.renk.sarma, &c.renk.butonlar] {
        color(h).ok_or_else(|| format!("geçersiz renk: {h}"))?;
    }
    for b in &c.buton {
        Action::parse(&b.eylem)?;
        u32::from_str_radix(&b.ikon, 16).ok().and_then(char::from_u32).ok_or_else(|| format!("geçersiz ikon: {}", b.ikon))?;
    }
    Ok(c)
}

/// Uygulamanın yanındaki config.toml; cargo ile derlenmişse proje kökündeki.
pub fn path() -> PathBuf {
    path_for(&std::env::current_exe().unwrap_or_default())
}

fn path_for(exe: &Path) -> PathBuf {
    // <proje>/target/<profil>/pad-kontrol.exe
    let target = exe.parent().and_then(Path::parent).filter(|d| d.ends_with("target"));
    let root = target.and_then(Path::parent).map(|d| d.join("config.toml"));
    root.filter(|p| p.exists()).unwrap_or_else(|| exe.with_file_name("config.toml"))
}

fn slot() -> &'static RwLock<Arc<Config>> {
    static C: OnceLock<RwLock<Arc<Config>>> = OnceLock::new();
    C.get_or_init(|| RwLock::new(Arc::new(parse(DEFAULT).expect("gömülü config geçerli olmalı"))))
}

pub fn get() -> Arc<Config> {
    slot().read().unwrap().clone()
}

/// Dosya değiştiyse okuyup çözer. Okunamayan dosya (ör. başka program kilitlemiş)
/// sonra yeniden denenir; hatalı dosya düzeltilene kadar bir kez bildirilir.
fn read_changed(p: &Path, last: &mut Option<SystemTime>) -> Result<Option<Config>, String> {
    let modified = std::fs::metadata(p).and_then(|m| m.modified()).ok();
    if modified == *last {
        return Ok(None);
    }
    let text = std::fs::read_to_string(p).map_err(|e| e.to_string())?;
    *last = modified;
    parse(text.trim_start_matches('\u{feff}')).map(Some)
}

/// Dosya değiştiyse yeniden okur. Hatalı dosyada eski ayarlar kalır.
pub fn reload(last: &mut Option<SystemTime>) -> Result<(), String> {
    let p = path();
    if !p.exists() {
        std::fs::write(&p, DEFAULT).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    if let Some(c) = read_changed(&p, last)? {
        *slot().write().unwrap() = Arc::new(c);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varsayilan_config_gecerli() {
        assert_eq!(parse(DEFAULT).unwrap().buton.len(), 5);
    }

    #[test]
    fn her_tus_yazilip_geri_okunur() {
        for vk in 0..=255 {
            let Some(t) = Trigger::from_vk(vk) else { continue };
            assert_eq!(parse(&with_trigger(DEFAULT, t)).unwrap().tus, t);
        }
        assert!(parse(&DEFAULT.replace("tus = \"sag-ctrl\"", "tus = \"a\"")).is_err());
    }

    #[test]
    fn config_yalnizca_exe_yaninda_veya_proje_kokunde_aranir() {
        let root = std::env::temp_dir().join(format!("pad-kontrol-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("config.toml"), DEFAULT).unwrap();
        let cargo = path_for(&root.join("target/release/pad-kontrol.exe"));
        let download = path_for(&root.join("indirilen/paket/pad-kontrol.exe"));
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(cargo, root.join("config.toml"));
        assert_eq!(download, root.join("indirilen/paket/config.toml"));
    }

    #[test]
    fn yazi_tuslari_secilemez() {
        // A, 5, boşluk, Enter, Esc, sol Ctrl, AltGr, Win
        for vk in [0x41, 0x35, 0x20, 0x0D, 0x1B, 0xA2, 0xA5, 0x5B] {
            assert_eq!(Trigger::from_vk(vk), None);
        }
    }

    #[test]
    fn tus_yazmak_dosyanin_kalanini_bozmaz() {
        let new = with_trigger(DEFAULT, Trigger(CAPS));
        let diff: Vec<_> = DEFAULT.lines().zip(new.lines()).filter(|(a, b)| a != b).collect();
        assert_eq!(diff, [("tus = \"sag-ctrl\"", "tus = \"caps\"")]);
        assert_eq!(DEFAULT.lines().count(), new.lines().count());
    }

    #[test]
    fn caps_turu_ayara_gore_degisir() {
        let mut c = parse(&with_trigger(DEFAULT, Trigger(CAPS))).unwrap();
        assert_eq!(c.kind(), Kind::Tap);
        c.caps_baska_programda = true;
        assert_eq!(c.kind(), Kind::Watched);
        c.tus = Trigger(0xA3);
        assert_eq!(c.kind(), Kind::Modifier);
    }

    #[test]
    fn hatali_eylem_reddedilir() {
        assert!(parse(&DEFAULT.replace("win+d", "win+olmayan")).is_err());
    }

    #[test]
    fn hatali_renk_reddedilir() {
        assert!(parse(&DEFAULT.replace("#39C5BB", "turkuaz")).is_err());
    }

    #[test]
    fn kilitli_dosya_kilit_acilinca_okunur() {
        use std::os::windows::fs::OpenOptionsExt;
        let p = std::env::temp_dir().join(format!("pad-kontrol-kilit-{}.toml", std::process::id()));
        std::fs::write(&p, DEFAULT).unwrap();
        let mut last = None;
        let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&p).unwrap();
        let locked = read_changed(&p, &mut last);
        drop(lock);
        let after = read_changed(&p, &mut last);
        std::fs::remove_file(&p).unwrap();
        assert!(locked.is_err());
        assert!(after.unwrap().is_some());
    }

    #[test]
    fn hatali_dosya_bir_kez_bildirilir() {
        let p = std::env::temp_dir().join(format!("pad-kontrol-hatali-{}.toml", std::process::id()));
        std::fs::write(&p, "tus = 5").unwrap();
        let mut last = None;
        let (first, second) = (read_changed(&p, &mut last), read_changed(&p, &mut last));
        std::fs::remove_file(&p).unwrap();
        assert!(first.is_err());
        assert!(second.unwrap().is_none());
    }

    #[test]
    fn yanlis_yazilmis_ayar_reddedilir() {
        assert!(parse(&DEFAULT.replace("caps_baska_programda =", "caps_baska_program =")).is_err());
        assert!(parse(&DEFAULT.replace("[his]", "[his]\nhiz = 2")).is_err());
    }

    #[test]
    fn anlamsiz_hassasiyet_reddedilir() {
        for v in ["nan", "inf", "0.0", "-100.0", "1e9"] {
            assert!(parse(&DEFAULT.replace("ses = 100.0", &format!("ses = {v}"))).is_err(), "ses = {v}");
            assert!(parse(&DEFAULT.replace("parlaklik = 100.0", &format!("parlaklik = {v}"))).is_err(), "parlaklik = {v}");
        }
    }

    #[test]
    fn tus_yazmak_yorumu_ve_satir_sonlarini_korur() {
        let new = with_trigger("# ayarlar\r\ntus = \"caps\" # benim notum\r\n[kenar]\r\n", Trigger(0xA3));
        assert_eq!(new, "# ayarlar\r\ntus = \"sag-ctrl\" # benim notum\r\n[kenar]\r\n");
    }
}
