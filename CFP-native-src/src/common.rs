// Shared helpers: paths, log file, memory size, console hiding.

use std::io::Write;
use std::path::Path;

pub static APP_ROOT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
static LOG_PATH: std::sync::LazyLock<parking_lot::Mutex<Option<String>>> =
    std::sync::LazyLock::new(|| parking_lot::Mutex::new(None));

pub fn set_log_path(p: String) {
    *LOG_PATH.lock() = Some(p);
}

pub fn logf(msg: &str) {
    let path = match LOG_PATH.lock().clone() {
        Some(p) => p,
        None => return,
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let _ = std::fs::metadata(&path).map(|m| {
        if m.len() > 256 << 10 {
            let _ = std::fs::write(&path, b"");
        }
    });
    if let Ok(mut f) = std::fs::OpenOptions::new().append(true).create(true).open(&path) {
        let _ = writeln!(f, "{}  {}", fmt_ts(now), msg);
    }
}

fn fmt_ts(secs: u64) -> String {
    // "YYYY-MM-DD HH:MM:SS" (UTC is fine for a log file)
    let (y, m, d) = civil_from_days((secs / 86400) as i64);
    let rem = secs % 86400;
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", y, m, d, rem / 3600, (rem % 3600) / 60, rem % 60)
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Per-user data: %APPDATA%\CFP on Windows. Files from the old `User` folder
/// next to the program are copied there once.
pub fn user_dir() -> String {
    static DIR: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let root = APP_ROOT.get().cloned().unwrap_or_default();
        let portable = format!("{}/User", root);
        let dir = std::env::var("APPDATA")
            .ok()
            .map(|d| format!("{}\\CFP", d))
            .or_else(|| std::env::var("XDG_DATA_HOME").ok().map(|d| format!("{}/CFP", d)))
            .or_else(|| std::env::var("HOME").ok().map(|d| format!("{}/.local/share/CFP", d)))
            .unwrap_or_else(|| portable.clone());
        if std::fs::create_dir_all(&dir).is_err() {
            let _ = std::fs::create_dir_all(&portable);
            return portable;
        }
        for name in ["settings.json", "archive.json", "streak.txt"] {
            let (old, new) = (format!("{}/{}", portable, name), format!("{}/{}", dir, name));
            if !Path::new(&new).exists() && Path::new(&old).is_file() {
                let _ = std::fs::copy(old, new);
            }
        }
        dir
    })
    .clone()
}


/// The folder that holds CFP.exe together with Pieces/, Sounds/, Bots/ ...
pub fn find_root(flag_root: &str) -> String {
    let mut cands: Vec<String> = vec![];
    if !flag_root.is_empty() {
        cands.push(flag_root.to_string());
    }
    if let Ok(env) = std::env::var("CFP_ROOT") {
        if !env.is_empty() {
            cands.push(env);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(p) = exe.parent() {
            cands.push(p.to_string_lossy().to_string());
        }
    }
    if let Ok(wd) = std::env::current_dir() {
        cands.push(wd.to_string_lossy().to_string());
    }
    for c in cands {
        if Path::new(&format!("{}/Pieces", c)).is_dir() {
            // `absolute` (not `canonicalize`) keeps a plain C:\... path on Windows
            return std::path::absolute(&c)
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or(c);
        }
    }
    String::new()
}


pub fn max_hash_mb() -> i32 {
    let ram = total_ram_mb();
    if ram <= 0 {
        return 1024;
    }
    (ram / 4).clamp(16, 16384)
}

#[cfg(windows)]
pub fn total_ram_mb() -> i32 {
    #[repr(C)]
    struct MemoryStatusEx {
        length: u32,
        memory_load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page_file: u64,
        avail_page_file: u64,
        total_virtual: u64,
        avail_virtual: u64,
        avail_extended_virtual: u64,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(lp: *mut MemoryStatusEx) -> i32;
    }
    let mut ms = MemoryStatusEx {
        length: std::mem::size_of::<MemoryStatusEx>() as u32,
        memory_load: 0,
        total_phys: 0,
        avail_phys: 0,
        total_page_file: 0,
        avail_page_file: 0,
        total_virtual: 0,
        avail_virtual: 0,
        avail_extended_virtual: 0,
    };
    let ok = unsafe { GlobalMemoryStatusEx(&mut ms) };
    if ok == 0 {
        0
    } else {
        (ms.total_phys / (1024 * 1024)) as i32
    }
}

#[cfg(not(windows))]
pub fn total_ram_mb() -> i32 {
    let txt = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    for line in txt.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            if let Some(kb) = rest.split_whitespace().next() {
                return kb.parse::<i32>().unwrap_or(0) / 1024;
            }
        }
    }
    0
}

#[cfg(windows)]
pub fn show_error(title: &str, msg: &str) {
    let t: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let m: Vec<u16> = msg.encode_utf16().chain(std::iter::once(0)).collect();
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hwnd: *mut u8, text: *const u16, caption: *const u16, utype: u32) -> i32;
    }
    unsafe {
        MessageBoxW(std::ptr::null_mut(), m.as_ptr(), t.as_ptr(), 0x10);
    }
}

#[cfg(not(windows))]
pub fn show_error(title: &str, msg: &str) {
    eprintln!("{}: {}", title, msg);
}


#[cfg(windows)]
pub fn hide_console(cmd: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
    cmd.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
}

#[cfg(not(windows))]
pub fn hide_console(_cmd: &mut std::process::Command) {}


