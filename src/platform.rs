// Things that talk to the operating system: sounds, clipboard, file dialogs.

use std::collections::HashMap;
use std::path::PathBuf;
#[allow(unused_imports)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

// ---------------------------------------------------------------- sounds
type SoundMap = HashMap<String, &'static [u8]>;
static SOUNDS: parking_lot::Mutex<Option<std::sync::Arc<SoundMap>>> = parking_lot::Mutex::new(None);
pub static SOUND_ON: AtomicBool = AtomicBool::new(true);

pub fn set_sounds(m: std::sync::Arc<SoundMap>) {
    *SOUNDS.lock() = Some(m);
}

#[cfg(windows)]
pub fn play(name: &str) {
    if !SOUND_ON.load(Ordering::Relaxed) {
        return;
    }
    #[link(name = "winmm")]
    extern "system" {
        fn PlaySoundW(data: *const u8, module: *mut u8, flags: u32) -> i32;
    }
    let m = SOUNDS.lock().clone();
    if let Some(b) = m.as_ref().and_then(|m| m.get(name)) {
        // SND_MEMORY | SND_ASYNC | SND_NODEFAULT
        unsafe {
            PlaySoundW(b.as_ptr(), std::ptr::null_mut(), 0x0004 | 0x0001 | 0x0002);
        }
    }
}

#[cfg(not(windows))]
pub fn play(_name: &str) {}

// ------------------------------------------------------------- clipboard
#[cfg(windows)]
pub fn clipboard_set(s: &str) -> bool {
    arboard::Clipboard::new().and_then(|mut c| c.set_text(s.to_string())).is_ok()
}
#[cfg(windows)]
pub fn clipboard_get() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok()
}

#[cfg(not(windows))]
thread_local! { static CLIP: std::cell::RefCell<String> = std::cell::RefCell::new(String::new()); }
#[cfg(not(windows))]
pub fn clipboard_set(s: &str) -> bool {
    CLIP.with(|c| *c.borrow_mut() = s.to_string());
    true
}
#[cfg(not(windows))]
pub fn clipboard_get() -> Option<String> {
    let s = CLIP.with(|c| c.borrow().clone());
    if s.is_empty() { None } else { Some(s) }
}

// ----------------------------------------------------------- file dialogs
#[cfg(windows)]
pub fn pick_pgn_open() -> Option<PathBuf> {
    rfd::FileDialog::new().add_filter("PGN", &["pgn", "txt"]).pick_file()
}
#[cfg(windows)]
pub fn pick_pgn_save() -> Option<PathBuf> {
    rfd::FileDialog::new().add_filter("PGN", &["pgn"]).set_file_name("game.pgn").save_file()
}
#[cfg(not(windows))]
pub fn pick_pgn_open() -> Option<PathBuf> {
    None
}
#[cfg(not(windows))]
pub fn pick_pgn_save() -> Option<PathBuf> {
    None
}
