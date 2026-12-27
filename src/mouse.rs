//! Hangi fare olaylarının touchpad'den geldiğine ve yutulacağına karar verir. Windows'a bağımlı değildir.
//! Windows bir tıklamanın fareden mi touchpad'den mi geldiğini söylemez;
//! ayrım pad raporlarının zamanından çıkarılır.

use std::time::Duration;

/// Dokunuşla yapılan tıklama, parmak kalktıktan biraz sonra gelir.
const TAP_GRACE: Duration = Duration::from_millis(350);
/// Parmağın değmesinden tıklamanın gelmesine kadar en fazla bu kadar geçer.
/// Daha uzun süren temas kaydırmadır, tıklama üretmez.
const TAP_WINDOW: Duration = Duration::from_millis(800);
/// İki parmakla kaydırma, parmaklar kalktıktan sonra da bir süre kaymayı sürdürür.
const SCROLL_GRACE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Input {
    Move,
    /// Düğmenin biti: sol 1, sağ 2, orta 4.
    Down(u8),
    Up(u8),
    Wheel,
    Other,
}

/// Olay anında touchpad'in durumu.
#[derive(Clone, Copy)]
pub struct Pad {
    /// Kontrol paneli açık mı?
    pub open: bool,
    pub touching: bool,
    /// Son rapordan beri geçen süre.
    pub quiet: Duration,
}

#[derive(Default)]
pub struct Clicks {
    down: bool,
    /// Tıklaması henüz gelmemiş son dokunuşun başlangıcı.
    tap: Option<Duration>,
    /// Basışı yutulan düğmeler; bırakışları da yutulur.
    swallowed: u8,
}

impl Clicks {
    /// Panel açıkken ana parmak pad'e değdi veya kalktı.
    pub fn finger(&mut self, on: bool, now: Duration) {
        if on && !self.down {
            self.tap = Some(now);
        }
        self.down = on;
    }

    /// Panel açıldı veya kapandı: sonraki temas yeni bir dokunuştur.
    pub fn reset_finger(&mut self) {
        self.down = false;
    }

    /// Olay yutulmalıysa true döner. Yutulan olayların yerine hiçbir şey gönderilmez: hook çalışırken
    /// fare olayı göndermek denendi, tıklamalar iki kez geliyor veya düğme takılı kalıyordu.
    pub fn swallow(&mut self, e: Input, pad: Pad, now: Duration) -> bool {
        match e {
            Input::Move => pad.open && pad.touching,
            Input::Wheel => pad.open && pad.quiet < SCROLL_GRACE,
            Input::Down(b) => {
                let from_pad = if pad.open { pad.touching || pad.quiet < TAP_GRACE } else { self.tap.is_some_and(|t| now.saturating_sub(t) < TAP_WINDOW) };
                if from_pad {
                    // Bir dokunuş tek tıklama üretir; sonraki tıklama gerçek faredendir.
                    self.tap = None;
                    self.swallowed |= b;
                } else {
                    self.swallowed &= !b;
                }
                from_pad
            }
            Input::Up(b) => {
                let ours = self.swallowed & b != 0;
                self.swallowed &= !b;
                ours
            }
            Input::Other => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const LEFT: u8 = 1;
    const OPEN: Pad = Pad { open: true, touching: false, quiet: Duration::from_secs(60) };
    const CLOSED: Pad = Pad { open: false, ..OPEN };

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Panel açıkken pad'e `len` ms dokunulmuş, sonra panel kapanmış.
    fn after_touch(len: u64) -> Clicks {
        let mut c = Clicks::default();
        c.finger(true, ms(0));
        c.finger(true, ms(len / 2));
        c.finger(false, ms(len));
        c
    }

    #[test]
    fn dokunus_tiklamasi_panel_kapansa_da_yutulur() {
        let mut c = after_touch(100);
        assert!(c.swallow(Input::Down(LEFT), CLOSED, ms(300)));
        assert!(c.swallow(Input::Up(LEFT), CLOSED, ms(310)));
    }

    #[test]
    fn bir_dokunus_tek_tiklama_yutar() {
        let mut c = after_touch(100);
        c.swallow(Input::Down(LEFT), CLOSED, ms(300));
        c.swallow(Input::Up(LEFT), CLOSED, ms(310));
        assert!(!c.swallow(Input::Down(LEFT), CLOSED, ms(400)));
    }

    #[test]
    fn kaydirmadan_hemen_sonra_gercek_fare_tiklar() {
        assert!(!after_touch(1500).swallow(Input::Down(LEFT), CLOSED, ms(1550)));
    }

    #[test]
    fn panel_acikken_pad_tiklamasi_yutulur() {
        let pad = Pad { touching: true, quiet: ms(5), ..OPEN };
        assert!(Clicks::default().swallow(Input::Down(LEFT), pad, ms(0)));
        assert!(Clicks::default().swallow(Input::Move, pad, ms(0)));
        // Parmak yeni kalktı, dokunuşun tıklaması yolda.
        assert!(Clicks::default().swallow(Input::Down(LEFT), Pad { quiet: ms(200), ..OPEN }, ms(0)));
    }

    #[test]
    fn panel_acikken_iki_parmak_kaydirma_yutulur() {
        assert!(Clicks::default().swallow(Input::Wheel, Pad { touching: true, quiet: ms(5), ..OPEN }, ms(0)));
        // Parmaklar kalkınca süren kayma da.
        assert!(Clicks::default().swallow(Input::Wheel, Pad { quiet: ms(900), ..OPEN }, ms(0)));
    }

    #[test]
    fn pad_kullanilmadikca_fareye_dokunulmaz() {
        let mut c = Clicks::default();
        // Panel açık olsa bile gerçek fare çalışır.
        for e in [Input::Move, Input::Down(LEFT), Input::Up(LEFT), Input::Wheel, Input::Other] {
            assert!(!c.swallow(e, OPEN, ms(0)));
        }
        for e in [Input::Move, Input::Down(LEFT), Input::Up(LEFT), Input::Wheel, Input::Other] {
            assert!(!c.swallow(e, CLOSED, ms(0)));
        }
    }
}
