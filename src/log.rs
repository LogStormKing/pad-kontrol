//! Sorun çıkarsa ne olduğunu anlamak için küçük olay kaydı.
//! Yalnızca uygulamanın kendi kararları yazılır, basılan tuşlar yazılmaz.

use std::{
    fs::File,
    io::Write,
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
    LOG.get_or_init(|| {
        let path = crate::config::path().with_file_name("pad-kontrol.log");
        let file = File::create(path).ok()?;
        Some(Mutex::new(Log { file, start: Instant::now(), lines: 0 }))
    });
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
