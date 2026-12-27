//! Pad üzerindeki temaslardan tek bir "ana parmak" seçer. Windows'a bağımlı değildir.

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Touch {
    /// Ana parmakla ilgili bir şey yok.
    None,
    At(f32, f32),
    Lifted,
    /// Aygıt bunun parmak değil avuç içi olduğuna karar verdi.
    Cancelled,
}

#[derive(Default)]
pub struct Contacts {
    down: Vec<u32>,
    /// Avuç içi sayılan temaslar. Kalkana kadar öyle kalır ve parmakları engellemez.
    palms: Vec<u32>,
    primary: Option<u32>,
}

impl Contacts {
    /// Ana parmak yalnızca pad'de başka parmak yokken dokunan parmaktır. O kalkınca
    /// geride kalan parmak veya avuç içi yeni bir hareket başlatamaz.
    pub fn update(&mut self, id: u32, tip: bool, finger: bool, pos: (f32, f32)) -> Touch {
        if !tip {
            self.down.retain(|d| *d != id);
            self.palms.retain(|p| *p != id);
            if self.primary == Some(id) {
                self.primary = None;
                return if finger { Touch::Lifted } else { Touch::Cancelled };
            }
            return Touch::None;
        }
        // Kesintiden sonra başka bir temas geldi: eski parmağın kalkışı kaçmış.
        if self.down.is_empty() && self.primary.is_some_and(|p| p != id) {
            self.primary = None;
            return Touch::Cancelled;
        }
        if !finger && !self.palms.contains(&id) {
            self.palms.push(id);
        }
        if self.palms.contains(&id) {
            self.down.retain(|d| *d != id);
            if self.primary == Some(id) {
                self.primary = None;
                return Touch::Cancelled;
            }
            return Touch::None;
        }
        if !self.down.contains(&id) {
            if self.down.is_empty() {
                self.primary = Some(id);
            }
            self.down.push(id);
        }
        if self.primary == Some(id) { Touch::At(pos.0, pos.1) } else { Touch::None }
    }

    pub fn any(&self) -> bool {
        !self.down.is_empty() || !self.palms.is_empty()
    }

    pub fn ignore_current(&mut self) {
        self.primary = None;
    }

    /// Rapor akışı kesildi: kalkış bilgisi kaçmış olabilir. Ana parmak
    /// geri gelirse kaldığı yerden sürer, diğerleri unutulur.
    pub fn forget(&mut self) {
        self.down.clear();
        self.palms.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const P: (f32, f32) = (0.5, 0.1);

    #[test]
    fn ilk_parmak_izlenir() {
        let mut c = Contacts::default();
        assert_eq!(c.update(1, true, true, P), Touch::At(0.5, 0.1));
        assert_eq!(c.update(2, true, true, (0.9, 0.9)), Touch::None);
        assert_eq!(c.update(1, false, true, P), Touch::Lifted);
    }

    #[test]
    fn geride_kalan_parmak_yeni_hareket_baslatmaz() {
        let mut c = Contacts::default();
        c.update(1, true, true, P);
        c.update(2, true, true, P);
        c.update(1, false, true, P);
        assert_eq!(c.update(2, true, true, P), Touch::None);
        assert_eq!(c.update(2, false, true, P), Touch::None);
        assert_eq!(c.update(3, true, true, P), Touch::At(0.5, 0.1));
    }

    #[test]
    fn avuc_ici_yok_sayilir() {
        let mut c = Contacts::default();
        assert_eq!(c.update(1, true, false, P), Touch::None);
        assert_eq!(c.update(1, false, false, P), Touch::None);
    }

    #[test]
    fn avuc_ici_dururken_parmak_calisir() {
        let mut c = Contacts::default();
        c.update(1, true, false, P);
        assert_eq!(c.update(2, true, true, P), Touch::At(0.5, 0.1));
        assert_eq!(c.update(1, true, false, P), Touch::None);
        assert_eq!(c.update(2, false, true, P), Touch::Lifted);
    }

    #[test]
    fn avuc_icine_donusen_temas_yeni_parmagi_engellemez() {
        let mut c = Contacts::default();
        c.update(1, true, true, P);
        c.update(1, true, false, P);
        assert_eq!(c.update(2, true, true, P), Touch::At(0.5, 0.1));
        // Aygıt fikir değiştirse bile avuç içi kalkana kadar parmak sayılmaz.
        c.update(2, false, true, P);
        assert_eq!(c.update(1, true, true, P), Touch::None);
    }

    #[test]
    fn kalkisi_kacan_avuc_sonraki_parmagi_engellemez() {
        let mut c = Contacts::default();
        c.update(1, true, false, P);
        c.forget();
        assert_eq!(c.update(1, true, true, P), Touch::At(0.5, 0.1));
    }

    #[test]
    fn parmak_avuc_icine_donusurse_iptal_olur() {
        let mut c = Contacts::default();
        c.update(1, true, true, P);
        assert_eq!(c.update(1, true, false, P), Touch::Cancelled);
        assert_eq!(c.update(1, true, true, P), Touch::None);
    }

    #[test]
    fn kesintiden_sonra_ayni_parmak_surer_yenisi_bastan_baslar() {
        let mut c = Contacts::default();
        c.update(1, true, true, P);
        c.forget();
        assert_eq!(c.update(1, true, true, P), Touch::At(0.5, 0.1));
        c.forget();
        assert_eq!(c.update(2, true, true, P), Touch::Cancelled);
        assert_eq!(c.update(2, true, true, P), Touch::At(0.5, 0.1));
        assert_eq!(c.update(2, false, true, P), Touch::Lifted);
    }

    #[test]
    fn tustan_once_duran_parmak_sayilmaz() {
        let mut c = Contacts::default();
        c.update(1, true, true, P);
        c.ignore_current();
        assert_eq!(c.update(1, true, true, P), Touch::None);
        assert_eq!(c.update(1, false, true, P), Touch::None);
        assert_eq!(c.update(1, true, true, P), Touch::At(0.5, 0.1));
    }
}
