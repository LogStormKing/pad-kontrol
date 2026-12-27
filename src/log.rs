//! Sorun çıkarsa ne olduğunu anlamak için küçük olay kaydı.
//! Yalnızca uygulamanın kendi kararları yazılır, basılan tuşlar yazılmaz.

use std::{
    fs::File,
    io::Write,
    path::Path,
    sync::{Mutex, OnceLock},
    time::Instant,
};

const MAX_LINES: u32 = 20_000;

struct Log {
    file: File,
    start: Instant,
    lines: u32,
}

static LOG: OnceLock<Option<Mutex<Log>>> = OnceLock::new();

pub fn init() {
    init_at(&crate::config::path().with_file_name("pad-kontrol.log"));
}

/// Önceki çalışmanın kaydı `.onceki.log` olarak kalır: çökmenin nedeni yeniden başlatınca silinmesin.
fn init_at(path: &Path) {
    LOG.get_or_init(|| {
        let _ = std::fs::rename(path, path.with_extension("onceki.log"));
        let file = File::create(path).ok()?;
        Some(Mutex::new(Log { file, start: Instant::now(), lines: 0 }))
    });
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        // Çökme kayıt sırasında olduysa kilit bizdedir, beklenmez.
        if let Some(Some(l)) = LOG.get()
            && let Ok(mut l) = l.try_lock()
        {
            let _ = writeln!(l.file, "ÇÖKTÜ: {p}");
        }
        default(p);
    }));
}

pub fn write(s: std::fmt::Arguments) {
    if let Some(Some(l)) = LOG.get()
        && let Ok(mut l) = l.lock()
        && l.lines < MAX_LINES
    {
        l.lines += 1;
        let t = l.start.elapsed().as_secs_f32();
        let _ = writeln!(l.file, "{t:9.3}  {s}");
    }
}

#[macro_export]
macro_rules! log {
    ($($a:tt)*) => { $crate::log::write(format_args!($($a)*)) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cokme_kaydedilir_ve_onceki_kayit_saklanir() {
        let dir = std::env::temp_dir().join(format!("pad-kontrol-kayit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pad-kontrol.log");
        std::fs::write(&path, "önceki çalışma").unwrap();
        init_at(&path);
        let _ = std::thread::spawn(|| panic!("deneme çökmesi")).join();
        let (now, before) = (std::fs::read_to_string(&path), std::fs::read_to_string(dir.join("pad-kontrol.onceki.log")));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(now.unwrap().contains("deneme çökmesi"));
        assert_eq!(before.unwrap(), "önceki çalışma");
    }
}
