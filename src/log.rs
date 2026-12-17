//! Minimal file logger (wallmusic.log next to the exe), also printed to stderr.
use std::fs::File;
use std::io::Write;
use std::sync::Mutex;

static LOG: Mutex<Option<File>> = Mutex::new(None);

pub fn init(path: &std::path::Path) {
    *LOG.lock().unwrap() = File::create(path).ok();
}

pub fn write(level: &str, msg: &str) {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let line = format!("{:02}:{:02}:{:02} [{}] {}\n", st.wHour, st.wMinute, st.wSecond, level, msg);
    eprint!("{line}");
    if let Some(f) = LOG.lock().unwrap().as_mut() {
        let _ = f.write_all(line.as_bytes());
        let _ = f.flush();
    }
}

#[macro_export]
macro_rules! info { ($($t:tt)*) => { $crate::log::write("INFO", &format!($($t)*)) } }
#[macro_export]
macro_rules! warn { ($($t:tt)*) => { $crate::log::write("WARNING", &format!($($t)*)) } }
