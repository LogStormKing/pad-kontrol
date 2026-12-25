//! Parmak konumunu harekete çevirir. Windows'a bağımlı değildir.
//! Koordinatlar 0..1 aralığında; (0,0) pad'in sol üst köşesi.

use crate::{
    config::{Config, Edges},
    contacts::Touch,
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Zone {
    Volume,
    Brightness,
    Seek,
    Buttons,
    Center,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Event {
    Begin(Zone),
    /// Yüzde cinsinden değişim (yukarı kaydırma pozitif).
    Slide(Zone, f32),
    /// +1 ileri, -1 geri
    Seek(i32),
    Highlight(Option<usize>),
    Fire(usize),
    End,
}

/// Parmak bu çizginin altına inerse üst şerit seçimi iptal olur.
const CANCEL_BELOW: f32 = 0.5;

/// Tek raporda bundan büyük sıçrama gerçek hareket değildir (ör. parmak değişti).
const JUMP: f32 = 0.25;

pub fn zone_at(x: f32, y: f32, e: &Edges) -> Zone {
    if y < e.ust {
        Zone::Buttons
    } else if x < e.sol {
        Zone::Brightness
    } else if x > 1.0 - e.sag {
        Zone::Volume
    } else if y > 1.0 - e.alt {
        Zone::Seek
    } else {
        Zone::Center
    }
}

/// Parmak hareketini (pad yüksekliğine oran) yüzde değişimine çevirir.
/// `full`: pad'i baştan sona kaydırınca istenen toplam değişim.
fn slider_curve(d: f32, full: f32) -> f32 {
    d * full
}

struct Active {
    zone: Zone,
    last: (f32, f32),
    acc: f32,
    slot: Option<usize>,
}

#[derive(Default)]
pub struct Gesture {
    active: Option<Active>,
    /// Bu Sağ Ctrl basışında buton çalıştı mı? Basış başına en fazla bir buton:
    /// titreyen temas Win+D gibi bir komutu seri şekilde gönderemesin.
    fired: bool,
}

impl Gesture {
    /// Her touchpad raporunda çağrılır.
    pub fn update(&mut self, touch: Touch, c: &Config) -> Vec<Event> {
        let (x, y) = match touch {
            Touch::At(x, y) => (x, y),
            Touch::Lifted => return self.end(true),
            Touch::Cancelled => return self.end(false),
            Touch::None => return Vec::new(),
        };
        let slot_of = |x: f32| ((x * c.buton.len() as f32) as usize).min(c.buton.len() - 1);
        let mut out = Vec::new();

        let Some(a) = &mut self.active else {
            let zone = match zone_at(x, y, &c.kenar) {
                Zone::Buttons if self.fired => Zone::Center,
                z => z,
            };
            let slot = (zone == Zone::Buttons).then(|| slot_of(x));
            out.push(Event::Begin(zone));
            if slot.is_some() {
                out.push(Event::Highlight(slot));
            }
            self.active = Some(Active { zone, last: (x, y), acc: 0.0, slot });
            return out;
        };

        let (dx, dy) = (x - a.last.0, a.last.1 - y);
        a.last = (x, y);
        if a.zone != Zone::Buttons && (dx.abs() > JUMP || dy.abs() > JUMP) {
            return out;
        }
        match a.zone {
            Zone::Volume | Zone::Brightness if dy != 0.0 => {
                let full = if a.zone == Zone::Volume { c.his.ses } else { c.his.parlaklik };
                out.push(Event::Slide(a.zone, slider_curve(dy, full)));
            }
            Zone::Seek => {
                a.acc += dx * c.his.sarma_adimi as f32;
                while a.acc.abs() >= 1.0 {
                    let dir = a.acc.signum();
                    a.acc -= dir;
                    out.push(Event::Seek(dir as i32));
                }
            }
            Zone::Buttons => {
                let slot = (y < CANCEL_BELOW).then(|| slot_of(x));
                if slot != a.slot {
                    a.slot = slot;
                    out.push(Event::Highlight(slot));
                }
            }
            _ => {}
        }
        out
    }

    fn end(&mut self, fire: bool) -> Vec<Event> {
        let Some(a) = self.active.take() else { return Vec::new() };
        let mut out = Vec::new();
        if let Some(s) = a.slot
            && fire
        {
            self.fired = true;
            out.push(Event::Fire(s));
        }
        out.push(Event::End);
        out
    }

    /// Tuş basıldı veya bırakıldı: yarım kalan hareket çalıştırılmaz.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;

    fn cfg() -> Config {
        config::parse(config::DEFAULT).unwrap()
    }

    fn run(points: &[(f32, f32)], lift: bool) -> Vec<Event> {
        let (mut g, c) = (Gesture::default(), cfg());
        let mut out = g.update(Touch::At(points[0].0, points[0].1), &c);
        // Gerçek pad gibi: iki nokta arası küçük adımlarla gidilir.
        for w in points.windows(2) {
            for i in 1..=10 {
                let k = i as f32 / 10.0;
                let at = Touch::At(w[0].0 + (w[1].0 - w[0].0) * k, w[0].1 + (w[1].1 - w[0].1) * k);
                out.extend(g.update(at, &c));
            }
        }
        if lift {
            out.extend(g.update(Touch::Lifted, &c));
        }
        out
    }

    fn slid(ev: &[Event], z: Zone) -> f32 {
        ev.iter().map(|e| if let Event::Slide(zz, d) = e { if *zz == z { *d } else { 0.0 } } else { 0.0 }).sum()
    }

    #[test]
    fn kenarlar_dogru_bolgeye_duser() {
        let e = cfg().kenar;
        assert_eq!(zone_at(0.95, 0.5, &e), Zone::Volume);
        assert_eq!(zone_at(0.05, 0.5, &e), Zone::Brightness);
        assert_eq!(zone_at(0.5, 0.95, &e), Zone::Seek);
        assert_eq!(zone_at(0.5, 0.05, &e), Zone::Buttons);
        assert_eq!(zone_at(0.5, 0.5, &e), Zone::Center);
        assert_eq!(zone_at(0.95, 0.05, &e), Zone::Buttons);
    }

    #[test]
    fn yukari_kaydirmak_sesi_artirir() {
        let ev = run(&[(0.95, 0.8), (0.95, 0.6), (0.95, 0.4)], true);
        assert!((slid(&ev, Zone::Volume) - 40.0).abs() < 0.01);
    }

    #[test]
    fn asagi_kaydirmak_parlakligi_azaltir() {
        assert!(slid(&run(&[(0.05, 0.4), (0.05, 0.6)], true), Zone::Brightness) < 0.0);
    }

    #[test]
    fn dokunmak_tek_basina_degeri_degistirmez() {
        assert_eq!(run(&[(0.95, 0.3)], true), vec![Event::Begin(Zone::Volume), Event::End]);
    }

    #[test]
    fn bolge_dokunulan_yerde_kilitli_kalir() {
        let ev = run(&[(0.95, 0.8), (0.5, 0.5), (0.05, 0.4)], true);
        assert_eq!(slid(&ev, Zone::Brightness), 0.0);
        assert!(slid(&ev, Zone::Volume) > 0.0);
    }

    #[test]
    fn sarma_yone_gore_adim_uretir() {
        let sum = |ev: Vec<Event>| ev.iter().map(|e| if let Event::Seek(d) = e { *d } else { 0 }).sum::<i32>();
        assert_eq!(sum(run(&[(0.3, 0.95), (0.57, 0.95)], true)), 3);
        assert_eq!(sum(run(&[(0.57, 0.95), (0.3, 0.95)], true)), -3);
    }

    #[test]
    fn buton_parmak_kalkinca_calisir() {
        let ev = run(&[(0.1, 0.05), (0.3, 0.05)], true);
        assert_eq!(ev[1..], [Event::Highlight(Some(0)), Event::Highlight(Some(1)), Event::Fire(1), Event::End]);
    }

    #[test]
    fn asagi_cekmek_butonu_iptal_eder() {
        let ev = run(&[(0.1, 0.05), (0.1, 0.7)], true);
        assert!(!ev.iter().any(|e| matches!(e, Event::Fire(_))));
    }

    #[test]
    fn tus_birakilinca_buton_calismaz() {
        let (mut g, c) = (Gesture::default(), cfg());
        g.update(Touch::At(0.1, 0.05), &c);
        g.reset();
        assert!(g.update(Touch::Lifted, &c).is_empty());
    }

    #[test]
    fn titreyen_temas_butonu_tekrar_tekrar_calistirmaz() {
        let (mut g, c) = (Gesture::default(), cfg());
        let mut fires = 0;
        for _ in 0..10 {
            let mut ev = g.update(Touch::At(0.5, 0.1), &c);
            ev.extend(g.update(Touch::Lifted, &c));
            fires += ev.iter().filter(|e| matches!(e, Event::Fire(_))).count();
        }
        assert_eq!(fires, 1, "Win+D {fires} kez gönderildi");
        g.reset();
        g.update(Touch::At(0.5, 0.1), &c);
        assert!(g.update(Touch::Lifted, &c).contains(&Event::Fire(2)), "yeni basışta buton yine çalışmalı");
    }

    #[test]
    fn avuc_ici_butonu_calistirmaz() {
        let (mut g, c) = (Gesture::default(), cfg());
        g.update(Touch::At(0.5, 0.1), &c);
        assert_eq!(g.update(Touch::Cancelled, &c), vec![Event::End]);
    }

    #[test]
    fn konum_sicramasi_sesi_firlatmaz() {
        let (mut g, c) = (Gesture::default(), cfg());
        g.update(Touch::At(0.95, 0.9), &c);
        assert_eq!(slid(&g.update(Touch::At(0.95, 0.3), &c), Zone::Volume), 0.0);
    }
}
