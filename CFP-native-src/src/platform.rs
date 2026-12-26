// Things that talk to the operating system: sounds, clipboard, file dialogs.

use std::collections::HashMap;
use std::path::PathBuf;
#[allow(unused_imports)]
use std::sync::atomic::{AtomicBool, Ordering};

// ---------------------------------------------------------------- sounds
type SoundMap = HashMap<String, std::sync::Arc<[u8]>>;
static SOUNDS: parking_lot::Mutex<Option<std::sync::Arc<SoundMap>>> = parking_lot::Mutex::new(None);
pub static SOUND_ON: AtomicBool = AtomicBool::new(true);

pub fn set_sounds(m: std::sync::Arc<SoundMap>, volume: i32) {
    #[cfg(windows)]
    {
        #[link(name = "winmm")]
        extern "system" { fn PlaySoundW(data: *const u8, module: *mut u8, flags: u32) -> i32; }
        // Stop the previous asynchronous sound before releasing its backing Arc.
        unsafe { PlaySoundW(std::ptr::null(), std::ptr::null_mut(), 0); }
    }
    if volume >= 100 {
        *SOUNDS.lock() = Some(m);
        return;
    }
    // quieter copy of every sound (16-bit PCM samples scaled)
    let mut out: SoundMap = HashMap::new();
    for (k, v) in m.iter() {
        out.insert(k.clone(), std::sync::Arc::<[u8]>::from(scale_wav(v, volume)));
    }
    *SOUNDS.lock() = Some(std::sync::Arc::new(out));
}

/// Scales the samples of a 16-bit PCM wav file (other formats are returned unchanged).
pub fn scale_wav(b: &[u8], volume: i32) -> Vec<u8> {
    let mut out = b.to_vec();
    if out.len() < 44 || &out[0..4] != b"RIFF" {
        return out;
    }
    let (mut pos, mut bits, mut fmt) = (12usize, 0u16, 0u16);
    while pos + 8 <= out.len() {
        let id = [out[pos], out[pos + 1], out[pos + 2], out[pos + 3]];
        let size = u32::from_le_bytes([out[pos + 4], out[pos + 5], out[pos + 6], out[pos + 7]]) as usize;
        let body = pos + 8;
        if &id == b"fmt " && body + 16 <= out.len() {
            fmt = u16::from_le_bytes([out[body], out[body + 1]]);
            bits = u16::from_le_bytes([out[body + 14], out[body + 15]]);
        } else if &id == b"data" {
            if fmt == 1 && bits == 16 {
                let end = (body + size).min(out.len());
                let g = volume.clamp(0, 100) as i32;
                let mut i = body;
                while i + 1 < end {
                    let s = i16::from_le_bytes([out[i], out[i + 1]]) as i32 * g / 100;
                    let nb = (s as i16).to_le_bytes();
                    out[i] = nb[0];
                    out[i + 1] = nb[1];
                    i += 2;
                }
            }
            break;
        }
        pos = body + size + (size & 1);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn volume_scales_pcm16_only() {
        let mut w = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&[1, 0, 1, 0, 0x44, 0xac, 0, 0, 0x88, 0x58, 1, 0, 2, 0, 16, 0]);
        w.extend_from_slice(b"data");
        w.extend_from_slice(&4u32.to_le_bytes());
        w.extend_from_slice(&1000i16.to_le_bytes());
        w.extend_from_slice(&(-2000i16).to_le_bytes());
        let q = scale_wav(&w, 50);
        let n = q.len();
        assert_eq!(i16::from_le_bytes([q[n - 4], q[n - 3]]), 500);
        assert_eq!(i16::from_le_bytes([q[n - 2], q[n - 1]]), -1000);
        assert_eq!(scale_wav(b"junk", 50), b"junk");
    }
}

#[cfg(windows)]
pub fn play(name: &str) {
    if !SOUND_ON.load(Ordering::Relaxed) || is_muted(name) {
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

static MUTED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// One bit per kind of sound: moves, captures, checks, game end.
pub fn set_muted(mask: u8) {
    MUTED.store(mask, std::sync::atomic::Ordering::Relaxed);
}

#[cfg_attr(not(windows), allow(dead_code))]
fn is_muted(name: &str) -> bool {
    let bit = if name.contains("capture") { 2 } else if name.contains("check") { 4 } else if name.contains("end") { 8 } else { 1 };
    MUTED.load(std::sync::atomic::Ordering::Relaxed) & bit != 0
}
