//! Paneli açan tuşun durum makinesi. Windows'a bağımlı değildir.
//!
//! Temel kural: uygulama hiçbir zaman "tuşa bas" deyip bırakmayı sonraya ertelemez.
//! Gönderdiği her basış aynı pakette bırakılır ve gerçek bırakma olayları asla yutulmaz.
//! Böylece bir olay kaçsa bile tuş takılı kalmaz.

use std::time::Duration;

/// Basılı tuş sürekli tekrar üretir; bu kadar susarsa bırakma olayı kaçmıştır.
const PAD_LOST: Duration = Duration::from_millis(1500);
/// Bundan kısa ve pad'e dokunulmayan basış, tuşun kendi işini yapar (ör. Caps Lock).
const TAP: Duration = Duration::from_millis(250);
/// Kısayol sırasında tekrar olmadığı için daha uzun beklenir: Sağ Ctrl basılı tutulup
/// C ile V arasında birkaç saniye geçebilir.
const CHORD_LOST: Duration = Duration::from_secs(10);
/// Hook'lar bu sırada tuşları göremediyse bırakma büyük ihtimalle kaçmıştır, daha az beklenir.
const CHORD_LOST_BLIND: Duration = Duration::from_secs(3);
const VK_ESC: u16 = 0x1B;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Key {
    /// Paneli açan tuş.
    Trigger,
    Modifier,
    Esc,
    Other(u16),
}

/// Paneli açan tuşun türü.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    /// Sağ Ctrl, Sağ Shift: başka tuşla birlikte basılırsa normal kısayol olarak çalışır.
    Modifier,
    /// Caps Lock, F tuşları...: kısa basış tuşun kendi işini yapar.
    Tap,
    /// Tuşu başka bir program (AutoHotkey) yönetiyor: yalnızca izlenir, hiçbir tuşa dokunulmaz.
    Watched,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Verdict {
    Pass,
    Swallow,
    /// Olayı yut, yerine tek pakette tetik+tuş bas-bırak gönder.
    Chord(u16),
    /// Olayı geçir, ayrıca tetik tuşunu tek pakette bas-bırak gönder.
    Tap,
    Quit,
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Mode {
    #[default]
    Idle,
    /// Touchpad kontrol paneli açık.
    Pad,
    /// Tetik tuşu + başka tuş kullanılıyor, panel kapalı.
    Chord,
    /// Başka değiştirici tuş zaten basılıydı: tetik tuşuna hiç karışılmıyor.
    Plain,
}

#[derive(Default)]
pub struct Keys {
    mode: Mode,
    last: Duration,
    pressed: Duration,
    /// Bu basışta pad kullanıldı mı?
    used: bool,
    /// Bu basışta hook'lar bir süre kör kaldı mı?
    blind: bool,
}

impl Keys {
    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn mark_used(&mut self) {
        self.used = true;
    }

    /// Hook'lar bir süre tuşları göremedi: bırakma olayı kaçmış olabilir.
    pub fn mark_blind(&mut self) {
        self.blind = true;
    }

    pub fn event(&mut self, key: Key, down: bool, other_modifier: bool, kind: Kind, now: Duration) -> Verdict {
        match self.step(key, down, other_modifier, kind, now) {
            Verdict::Swallow | Verdict::Chord(_) | Verdict::Tap if kind == Kind::Watched => Verdict::Pass,
            v => v,
        }
    }

    fn step(&mut self, key: Key, down: bool, other_modifier: bool, kind: Kind, now: Duration) -> Verdict {
        self.expire(now);
        if matches!(self.mode, Mode::Pad | Mode::Chord) {
            self.last = now;
        }
        match (key, down) {
            (Key::Trigger, true) => match self.mode {
                Mode::Idle if other_modifier => {
                    self.mode = Mode::Plain;
                    Verdict::Pass
                }
                Mode::Idle => {
                    *self = Keys { mode: Mode::Pad, last: now, pressed: now, used: false, blind: false };
                    Verdict::Swallow
                }
                Mode::Plain => Verdict::Pass,
                Mode::Pad | Mode::Chord => Verdict::Swallow,
            },
            (Key::Trigger, false) => {
                let tap = self.mode == Mode::Pad && !self.used && now.saturating_sub(self.pressed) < TAP;
                self.mode = Mode::Idle;
                if tap && kind == Kind::Tap { Verdict::Tap } else { Verdict::Pass }
            }
            (Key::Modifier, down) => {
                if down && self.mode == Mode::Pad {
                    self.mode = Mode::Chord;
                }
                Verdict::Pass
            }
            (Key::Esc, true) if self.mode == Mode::Pad => Verdict::Quit,
            (Key::Esc, true) if self.mode == Mode::Chord && kind == Kind::Modifier => Verdict::Chord(VK_ESC),
            (Key::Esc, _) => Verdict::Pass,
            (Key::Other(vk), true) if matches!(self.mode, Mode::Pad | Mode::Chord) => {
                self.mode = Mode::Chord;
                if kind == Kind::Modifier { Verdict::Chord(vk) } else { Verdict::Pass }
            }
            (Key::Other(_), _) => Verdict::Pass,
        }
    }

    /// Bırakma olayı kaçtıysa (kilit ekranı, yönetici penceresi) normale döner.
    pub fn expire(&mut self, now: Duration) {
        let limit = match self.mode {
            Mode::Pad => PAD_LOST,
            Mode::Chord if self.blind => CHORD_LOST_BLIND,
            Mode::Chord => CHORD_LOST,
            Mode::Idle | Mode::Plain => return,
        };
        if now.saturating_sub(self.last) > limit {
            self.mode = Mode::Idle;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    const C: u16 = b'C' as u16;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Sistemin gördüğü basılı tuşlar.
    struct Sys(HashSet<Key2>, Kind);
    #[derive(Hash, PartialEq, Eq, Debug, Clone, Copy)]
    enum Key2 {
        Ctrl,
        Mod,
        Esc,
        K(u16),
    }

    fn id(k: Key) -> Key2 {
        match k {
            Key::Trigger => Key2::Ctrl,
            Key::Modifier => Key2::Mod,
            Key::Esc => Key2::Esc,
            Key::Other(v) => Key2::K(v),
        }
    }

    impl Sys {
        fn raw(&mut self, k: Key, down: bool) {
            if down { self.0.insert(id(k)) } else { self.0.remove(&id(k)) };
        }
        fn feed(&mut self, keys: &mut Keys, k: Key, down: bool, t: Duration) -> Verdict {
            let v = keys.event(k, down, self.0.contains(&Key2::Mod), self.1, t);
            // Tap'te gerçek bırakma olayı da sisteme geçer.
            if matches!(v, Verdict::Pass | Verdict::Tap) {
                self.raw(k, down);
            }
            v
        }
    }

    #[test]
    fn sag_ctrl_paneli_acar_ve_kapatir() {
        let mut k = Keys::default();
        assert_eq!(k.event(Key::Trigger, true, false, Kind::Modifier, ms(0)), Verdict::Swallow);
        assert_eq!(k.mode(), Mode::Pad);
        assert_eq!(k.event(Key::Trigger, false, false, Kind::Modifier, ms(100)), Verdict::Pass);
        assert_eq!(k.mode(), Mode::Idle);
    }

    #[test]
    fn kisayol_calisir_ve_birakma_yutulmaz() {
        let mut k = Keys::default();
        k.event(Key::Trigger, true, false, Kind::Modifier, ms(0));
        assert_eq!(k.event(Key::Other(C), true, false, Kind::Modifier, ms(50)), Verdict::Chord(C));
        assert_eq!(k.mode(), Mode::Chord);
        assert_eq!(k.event(Key::Other(C), false, false, Kind::Modifier, ms(90)), Verdict::Pass);
    }

    #[test]
    fn birakma_kacarsa_klavye_normale_doner() {
        let (mut k, mut s) = (Keys::default(), Sys(HashSet::new(), Kind::Modifier));
        s.feed(&mut k, Key::Trigger, true, ms(0));
        // Bırakma olayı hiç gelmiyor.
        assert_eq!(s.feed(&mut k, Key::Other(C), true, ms(2000)), Verdict::Pass);
        s.feed(&mut k, Key::Other(C), false, ms(2050));
        assert!(s.0.is_empty());
    }

    /// Sağ Ctrl + C yapılmış, Sağ Ctrl hâlâ basılı (veya bırakıldığı görülmemiş).
    fn after_copy() -> Keys {
        let mut k = Keys::default();
        k.event(Key::Trigger, true, false, Kind::Modifier, ms(0));
        k.event(Key::Other(C), true, false, Kind::Modifier, ms(100));
        k.event(Key::Other(C), false, false, Kind::Modifier, ms(150));
        k
    }

    #[test]
    fn kisayollar_arasinda_beklemek_tusu_dusurmez() {
        let v = b'V' as u16;
        assert_eq!(after_copy().event(Key::Other(v), true, false, Kind::Modifier, ms(8000)), Verdict::Chord(v));
    }

    #[test]
    fn kisayolda_birakma_kacarsa_da_normale_doner() {
        assert_eq!(after_copy().event(Key::Other(C), true, false, Kind::Modifier, ms(10_500)), Verdict::Pass);
    }

    #[test]
    fn hook_kor_kaldiysa_kisayol_daha_erken_biter() {
        let mut k = after_copy();
        k.mark_blind();
        assert_eq!(k.event(Key::Other(C), true, false, Kind::Modifier, ms(3500)), Verdict::Pass);
    }

    #[test]
    fn korluk_sonraki_basisa_tasinmaz() {
        let mut k = after_copy();
        k.mark_blind();
        k.event(Key::Trigger, false, false, Kind::Modifier, ms(200));
        k.event(Key::Trigger, true, false, Kind::Modifier, ms(300));
        k.event(Key::Other(C), true, false, Kind::Modifier, ms(400));
        assert_eq!(k.event(Key::Other(C), true, false, Kind::Modifier, ms(5000)), Verdict::Chord(C));
    }

    #[test]
    fn sag_ctrl_shift_esc_gorev_yoneticisini_acar() {
        let mut k = Keys::default();
        k.event(Key::Trigger, true, false, Kind::Modifier, ms(0));
        k.event(Key::Modifier, true, false, Kind::Modifier, ms(50));
        assert_eq!(k.event(Key::Esc, true, false, Kind::Modifier, ms(100)), Verdict::Chord(0x1B));
        assert_eq!(k.event(Key::Esc, false, false, Kind::Modifier, ms(150)), Verdict::Pass);
    }

    #[test]
    fn kisa_basis_tusun_kendi_isini_yapar() {
        let mut k = Keys::default();
        assert_eq!(k.event(Key::Trigger, true, false, Kind::Tap, ms(0)), Verdict::Swallow);
        assert_eq!(k.event(Key::Trigger, false, false, Kind::Tap, ms(120)), Verdict::Tap);
        // Uzun basış paneldir, tuşun kendi işi çalışmaz.
        k.event(Key::Trigger, true, false, Kind::Tap, ms(1000));
        assert_eq!(k.event(Key::Trigger, false, false, Kind::Tap, ms(1600)), Verdict::Pass);
        // Kısa basışta pad kullanıldıysa da çalışmaz.
        k.event(Key::Trigger, true, false, Kind::Tap, ms(2000));
        k.mark_used();
        assert_eq!(k.event(Key::Trigger, false, false, Kind::Tap, ms(2100)), Verdict::Pass);
    }

    #[test]
    fn caps_basiliyken_yazilan_harf_oldugu_gibi_gecer() {
        let mut k = Keys::default();
        k.event(Key::Trigger, true, false, Kind::Tap, ms(0));
        assert_eq!(k.event(Key::Other(C), true, false, Kind::Tap, ms(50)), Verdict::Pass);
        assert_eq!(k.event(Key::Trigger, false, false, Kind::Tap, ms(100)), Verdict::Pass);
    }

    #[test]
    fn esc_acil_cikistir() {
        let mut k = Keys::default();
        assert_eq!(k.event(Key::Esc, true, false, Kind::Modifier, ms(0)), Verdict::Pass);
        k.event(Key::Trigger, true, false, Kind::Modifier, ms(10));
        assert_eq!(k.event(Key::Esc, true, false, Kind::Modifier, ms(20)), Verdict::Quit);
    }

    #[test]
    fn capste_hicbir_tusa_dokunulmaz() {
        let mut k = Keys::default();
        let e = Key::Other(b'E' as u16);
        assert_eq!(k.event(Key::Trigger, true, false, Kind::Watched, ms(0)), Verdict::Pass);
        assert_eq!(k.mode(), Mode::Pad);
        assert_eq!(k.event(e, true, false, Kind::Watched, ms(50)), Verdict::Pass);
        assert_eq!(k.mode(), Mode::Chord, "Caps + E kısayolunda panel kapanmalı");
        assert_eq!(k.event(e, false, false, Kind::Watched, ms(90)), Verdict::Pass);
        assert_eq!(k.event(Key::Trigger, false, false, Kind::Watched, ms(120)), Verdict::Pass);
        assert_eq!(k.mode(), Mode::Idle);
    }

    #[test]
    fn sesli_yazma_sirasinda_panel_acilmaz() {
        // Sağ Ctrl (başka programın sesli yazma tuşu) basılıyken Caps'e basılıyor.
        let mut k = Keys::default();
        k.event(Key::Trigger, true, true, Kind::Watched, ms(0));
        assert_eq!(k.mode(), Mode::Plain);
    }

    #[test]
    fn panel_acikken_sesli_yazma_baslarsa_panel_kapanir() {
        let mut k = Keys::default();
        k.event(Key::Trigger, true, false, Kind::Watched, ms(0));
        assert_eq!(k.event(Key::Modifier, true, false, Kind::Watched, ms(300)), Verdict::Pass);
        assert_eq!(k.mode(), Mode::Chord);
    }

    /// Rastgele tuş dizileri; hook bazı olayları hiç görmüyor.
    /// Fiziksel tuşların hepsi bırakılınca sistemde basılı tuş kalmamalı.
    #[test]
    fn hicbir_sirada_tus_takili_kalmaz() {
        let all = [Key::Trigger, Key::Modifier, Key::Other(C), Key::Other(b'D' as u16)];
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut rnd = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        for round in 0..30_000 {
            let kind = [Kind::Modifier, Kind::Tap, Kind::Watched][round % 3];
            let (mut k, mut s, mut t) = (Keys::default(), Sys(HashSet::new(), kind), 0);
            let mut held: Vec<Key> = Vec::new();
            for _ in 0..30 {
                t += rnd(400);
                let key = all[rnd(4) as usize];
                let down = !held.contains(&key) || rnd(3) == 0;
                if down { held.push(key) } else { held.retain(|h| *h != key) }
                // Kaçan olay hook'a uğramadan sisteme gider.
                if rnd(8) == 0 { s.raw(key, down) } else { s.feed(&mut k, key, down, ms(t)); }
            }
            for key in all {
                if held.contains(&key) {
                    s.feed(&mut k, key, false, ms(t + 5));
                }
            }
            assert!(s.0.is_empty(), "takılı kalan: {:?}", s.0);
        }
    }
}
