//! Spaced repetition of missed positions, backup/restore, welcome screen,
//! opening statistics and the ticking Lichess clock.

use std::io::{Read, Write};
use std::path::PathBuf;

use serde_json::{json, Value};

use crate::app::App;
use crate::{logf, platform, user_dir};

const FILES: [&str; 7] = ["repertoire.json", "settings.json", "archive.json", "streak.txt", "drills.json", "profile.json", "current.json"];

fn file(name: &str) -> PathBuf {
    PathBuf::from(user_dir()).join(name)
}

fn day() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 86400).unwrap_or(0)
}

fn cards() -> Vec<Value> {
    std::fs::read_to_string(file("drills.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn store(v: &[Value]) {
    if let Err(e) = std::fs::write(file("drills.json"), Value::from(v.to_vec()).to_string()) {
        logf(&format!("drills: {}", e));
    }
}

/// (position, best move) pairs whose review day has come.
pub fn due() -> Vec<(String, String)> {
    cards()
        .iter()
        .filter(|c| c["due"].as_u64().unwrap_or(0) <= day())
        .filter_map(|c| Some((c["fen"].as_str()?.to_string(), c["best"].as_str()?.to_string())))
        .collect()
}

/// A miss comes back tomorrow; each later success triples the wait, up to a month.
pub fn record(fen: &str, best: &str, right: bool, missed_before: bool) {
    let mut v = cards();
    let at = v.iter().position(|c| c["fen"] == fen);
    if !right {
        let card = json!({"fen": fen, "best": best, "gap": 1, "due": day() + 1});
        match at {
            Some(i) => v[i] = card,
            None => v.push(card),
        }
    } else {
        let Some(i) = at else { return };
        if missed_before || v[i]["due"].as_u64().unwrap_or(0) > day() {
            return;
        }
        let gap = v[i]["gap"].as_u64().unwrap_or(1) * 3;
        if gap > 30 {
            v.remove(i);
        } else {
            v[i]["gap"] = gap.into();
            v[i]["due"] = (day() + gap).into();
        }
    }
    store(&v);
}

fn zip_to(path: &std::path::Path) -> std::io::Result<()> {
    let mut z = zip::ZipWriter::new(std::fs::File::create(path)?);
    for name in FILES {
        if let Ok(data) = std::fs::read(file(name)) {
            z.start_file(name, zip::write::SimpleFileOptions::default())?;
            z.write_all(&data)?;
        }
    }
    z.finish()?;
    Ok(())
}

/// Restores only the known files, after checking that each one is readable.
fn unzip_from(path: &std::path::Path) -> std::io::Result<usize> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(path)?)?;
    let mut found = vec![];
    for name in FILES {
        let Ok(entry) = z.by_name(name) else { continue };
        let mut data = vec![];
        entry.take(64 << 20).read_to_end(&mut data)?;
        if name.ends_with(".json") && serde_json::from_slice::<Value>(&data).is_err() {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, name));
        }
        found.push((name, data));
    }
    for (name, data) in &found {
        // keep what is being replaced
        let _ = std::fs::copy(file(name), file(&format!("{}.before-restore", name)));
        std::fs::write(file(name), data)?;
    }
    Ok(found.len())
}

impl App {
    /// A weekly copy of the user's files next to them.
    pub fn auto_backup(&self) {
        platform::set_muted(self.st.ui.muted);
        let path = file("auto-backup.zip");
        let fresh = std::fs::metadata(&path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age.as_secs() < 7 * 86_400);
        if !self.st.ui.no_auto_backup && !fresh {
            if let Err(e) = zip_to(&path) {
                logf(&format!("auto backup: {}", e));
            }
        }
    }

    pub fn backup(&mut self) {
        #[cfg(windows)]
        let path = rfd::FileDialog::new().add_filter("zip", &["zip"]).set_file_name("cfp-backup.zip").save_file();
        #[cfg(not(windows))]
        let path = Some(file("cfp-backup.zip"));
        let Some(path) = path else { return };
        let ok = zip_to(&path).map_err(|e| logf(&format!("backup: {}", e))).is_ok();
        let msg = self.x(if ok { "export-ok" } else { "export-fail" });
        self.toast(msg);
    }

    pub fn restore(&mut self) {
        #[cfg(windows)]
        let path = rfd::FileDialog::new().add_filter("zip", &["zip"]).pick_file();
        #[cfg(not(windows))]
        let path = Some(file("cfp-backup.zip"));
        let Some(path) = path else { return };
        let ok = matches!(unzip_from(&path), Ok(n) if n > 0);
        let msg = self.x(if ok { "restored" } else { "export-fail" });
        self.toast(msg);
    }

    pub fn welcome_close(&mut self) {
        let _ = std::fs::write(file("welcome.seen"), "1");
        if let Some(ui) = self.ui() {
            ui.set_welcome_text("".into());
        }
    }

    pub fn show_welcome(&mut self) {
        if !file("welcome.seen").exists() {
            if let Some(ui) = self.ui() {
                ui.set_welcome_text(self.x("welcome").into());
                ui.set_welcome_ok(self.x("welcome-ok").into());
            }
        }
    }

    /// Results per opening and the accuracy of the latest reviewed games.
    pub fn deep_stats(&self) -> String {
        let mut openings: std::collections::BTreeMap<String, [u32; 2]> = Default::default();
        let mut recent = vec![];
        for item in &self.arch_items {
            let Some(g) = item["id"].as_str().and_then(crate::archive::get) else { continue };
            let pgn = g["pgn"].as_str().unwrap_or("");
            // opening = the first two moves of each side
            let body: String = pgn.lines().filter(|l| !l.starts_with('[')).collect::<Vec<_>>().join(" ");
            let mut depth = 0;
            let moves: Vec<&str> = body
                .split_whitespace()
                .filter(|t| {
                    let inside = depth > 0 || t.starts_with('{');
                    depth += t.matches('{').count() as i32 - t.matches('}').count() as i32;
                    !inside && !t.ends_with('.')
                })
                .take(4)
                .collect();
            let black = g["myColor"] == "black";
            let result = g["result"].as_str().unwrap_or("");
            let won = result == "win" || result == if black { "0-1" } else { "1-0" };
            if !moves.is_empty() {
                let e = openings.entry(moves.join(" ")).or_default();
                e[0] += 1;
                e[1] += won as u32;
            }
            if let Some(a) = g.pointer(if black { "/review/bAcc" } else { "/review/wAcc" }).and_then(|v| v.as_f64()) {
                recent.push(a);
            }
        }
        let mut top: Vec<_> = openings.into_iter().collect();
        top.sort_by(|a, b| b.1[0].cmp(&a.1[0]));
        let mut out = String::new();
        for (name, [n, w]) in top.into_iter().take(5) {
            out += &format!("\n{}: {} · {}% {}", name, n, w * 100 / n, self.x("st-win"));
        }
        // the archive lists the newest first: draw oldest to newest
        for a in recent.iter().take(10).rev() {
            out += &format!("\n{} {:.0}%", "▮".repeat((*a / 5.0).clamp(0.0, 20.0) as usize), a);
        }
        out
    }

    /// Counts the running Lichess clock down between server updates.
    pub fn li_tick(&mut self) {
        let Some((mut w, mut b, since)) = self.li_clock else { return };
        if self.net.is_none() {
            self.li_clock = None;
            return;
        }
        if self.game.moves.len() >= 2 {
            let gone = since.elapsed().as_millis() as u64;
            if self.game.head_turn() == shakmaty::Color::White {
                w = w.saturating_sub(gone);
            } else {
                b = b.saturating_sub(gone);
            }
        }
        let t = |ms: u64| format!("{}:{:02}", ms / 60_000, ms / 1000 % 60);
        let text = format!("Lichess  ○ {}  ● {}", t(w), t(b));
        if text != self.net_status {
            self.net_status = text;
            if let Some(ui) = self.ui() {
                ui.set_net_status(self.net_status.as_str().into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn restore_refuses_a_broken_archive_file() {
        let p = std::env::temp_dir().join("cfp-bad-backup.zip");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
        z.start_file("archive.json", zip::write::SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut z, b"{broken").unwrap();
        z.finish().unwrap();
        assert!(super::unzip_from(&p).is_err());
        let _ = std::fs::remove_file(p);
    }
}
