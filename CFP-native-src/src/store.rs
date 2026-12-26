//! Download centre: engines and Maia from their official GitHub releases,
//! and the categories of the settings screen.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use slint::{ModelRc, SharedString, VecModel};

use crate::app::App;
use crate::{logf, with_app, CatRow, DlRow};

const GH: &str = "https://github.com/";

pub struct Item {
    name: &'static str,
    repo: &'static str,
    /// release asset for CPUs with AVX2, and for older ones ("" = same)
    assets: [&'static str; 2],
    /// installed file name in engines/ (empty for the Maia pack)
    file: &'static str,
    note: &'static str,
}

const fn item(name: &'static str, repo: &'static str, avx2: &'static str, old: &'static str, file: &'static str, note: &'static str) -> Item {
    Item { name, repo, assets: [avx2, old], file, note }
}

const SF: &str = "official-stockfish/Stockfish";
pub const CATALOG: [Item; 9] = [
    item("Stockfish 19", SF, "sf_19/stockfish-windows-x86-64-universal.zip", "", "stockfish-19.exe", "GPL-3.0"),
    item("Stockfish 17.1", SF, "sf_17.1/stockfish-windows-x86-64-avx2.zip", "sf_17.1/stockfish-windows-x86-64-sse41-popcnt.zip", "stockfish-17.1.exe", "GPL-3.0"),
    item("Stockfish 17", SF, "sf_17/stockfish-windows-x86-64-avx2.zip", "sf_17/stockfish-windows-x86-64-sse41-popcnt.zip", "stockfish-17.exe", "GPL-3.0"),
    item("Stockfish 16.1", SF, "sf_16.1/stockfish-windows-x86-64-avx2.zip", "sf_16.1/stockfish-windows-x86-64-sse41-popcnt.zip", "stockfish-16.1.exe", "GPL-3.0"),
    item("Berserk 14", "jhonnold/berserk", "14/berserk-14-avx2.exe", "14/berserk-14-sse41.exe", "berserk-14.exe", "GPL-3.0"),
    item("Obsidian 16", "gab8192/Obsidian", "v16.0/Obsidian160-avx2.exe", "-", "obsidian-16.exe", "AVX2"),
    item("Caissa 2.0", "Witek902/Caissa", "2.0/caissa-2.0-x64-avx2.exe", "2.0/caissa-2.0-x64-sse4-popcnt.exe", "caissa-2.0.exe", "MIT"),
    item("Fairy-Stockfish 14", "fairy-stockfish/Fairy-Stockfish", "fairy_sf_14/fairy-stockfish_x86-64-modern.exe", "", "variants/fairy.exe", "GPL-3.0"),
    item("Maia 1100–1900 + lc0", "CSSLab/maia-chess", "lc0", "", "", "lc0: github.com/LeelaChessZero/lc0"),
];

const LC0: &str = "LeelaChessZero/lc0/releases/download/v0.32.1/lc0-v0.32.1-windows-cpu-openblas.zip";

fn avx2() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::arch::is_x86_feature_detected!("avx2")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

/// Downloads to `dest.part` first, so a broken download never looks installed.
fn fetch(url: &str, dest: &Path, progress: &dyn Fn(u64, u64)) -> Result<(), String> {
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(20)).timeout_read(Duration::from_secs(60)).build();
    let resp = agent.get(url).call().map_err(|e| e.to_string())?;
    let total: u64 = resp.header("Content-Length").and_then(|v| v.parse().ok()).unwrap_or(0);
    let part = dest.with_extension("part");
    let mut out = std::fs::File::create(&part).map_err(|e| e.to_string())?;
    let mut input = resp.into_reader().take(1 << 30);
    let mut buf = vec![0u8; 64 * 1024];
    let (mut done, mut shown) = (0u64, 0u64);
    loop {
        let n = input.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        done += n as u64;
        if done - shown >= 512 * 1024 {
            shown = done;
            progress(done, total);
        }
    }
    drop(out);
    if total > 0 && done != total {
        return Err("incomplete download".into());
    }
    std::fs::rename(part, dest).map_err(|e| e.to_string())
}

/// Extracts the files `keep` accepts, ignoring any folders inside the zip.
fn unpack(zip: &Path, dir: &Path, keep: impl Fn(&str) -> Option<String>) -> Result<usize, String> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(zip).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let mut count = 0;
    for i in 0..z.len() {
        let mut e = z.by_index(i).map_err(|e| e.to_string())?;
        let base = e.name().rsplit(['/', '\\']).next().unwrap_or("").to_string();
        if e.is_dir() || base.is_empty() || base == ".." {
            continue;
        }
        if let Some(name) = keep(&base) {
            let mut out = std::fs::File::create(dir.join(name)).map_err(|e| e.to_string())?;
            std::io::copy(&mut e, &mut out).map_err(|e| e.to_string())?;
            count += 1;
        }
    }
    Ok(count)
}

fn install(it: &Item, engines: &Path, progress: &dyn Fn(u64, u64)) -> Result<(), String> {
    std::fs::create_dir_all(engines).map_err(|e| e.to_string())?;
    if it.file.is_empty() {
        let dir = engines.join("maia");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let zip = dir.join("lc0.zip");
        fetch(&format!("{}{}", GH, LC0), &zip, progress)?;
        unpack(&zip, &dir, |n| Some(n.to_string()))?;
        let _ = std::fs::remove_file(zip);
        for n in 11..=19 {
            let name = format!("maia-{}00.pb.gz", n);
            fetch(&format!("{}{}/releases/download/v1.0/{}", GH, it.repo, name), &dir.join(&name), progress)?;
        }
        return Ok(());
    }
    let asset = if avx2() || it.assets[1].is_empty() { it.assets[0] } else { it.assets[1] };
    if asset == "-" {
        return Err("this engine needs a CPU with AVX2".into());
    }
    let url = format!("{}{}/releases/download/{}", GH, it.repo, asset);
    let dest = engines.join(it.file);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    if !asset.ends_with(".zip") {
        return fetch(&url, &dest, progress);
    }
    let zip = engines.join("download.zip");
    fetch(&url, &zip, progress)?;
    let n = unpack(&zip, engines, |n| (n.ends_with(".exe") && n.to_lowercase().contains("stockfish")).then(|| it.file.to_string()))?;
    let _ = std::fs::remove_file(zip);
    if n == 0 {
        Err("no engine inside the download".into())
    } else {
        Ok(())
    }
}

impl App {
    fn installed(&self, it: &Item) -> bool {
        if it.file.is_empty() {
            !crate::maia::available().is_empty()
        } else {
            PathBuf::from(crate::engine::engines_dir()).join(it.file).is_file()
        }
    }

    pub fn store_get(&mut self, i: usize) {
        let Some(it) = CATALOG.get(i) else { return };
        if self.dl_busy {
            return;
        }
        self.dl_busy = true;
        self.dl_text = format!("{} …", it.name);
        self.refresh();
        let dir = PathBuf::from(crate::engine::engines_dir());
        std::thread::spawn(move || {
            let result = install(it, &dir, &|done, total| {
                let text = format!("{}  {} / {} MB", it.name, done / 1_000_000, total / 1_000_000);
                let _ = slint::invoke_from_event_loop(move || {
                    with_app(|a| {
                        a.dl_text = text;
                        a.refresh();
                    });
                });
            });
            let _ = slint::invoke_from_event_loop(move || {
                with_app(|a| {
                    a.dl_busy = false;
                    a.dl_text = match result {
                        Ok(()) => {
                            a.engine_present = true;
                            a.engine_failed = false;
                            let key = if it.file.is_empty() { "dl-restart" } else { "engine-added" };
                            format!("{}: {}", it.name, a.x(key))
                        }
                        Err(e) => {
                            logf(&format!("download {}: {}", it.name, e));
                            format!("{}: {}", it.name, a.x("export-fail"))
                        }
                    };
                    a.refresh();
                });
            });
        });
    }

    /// Remove a downloaded engine (the Maia pack as a whole).
    pub fn store_delete(&mut self, i: usize) {
        let Some(it) = CATALOG.get(i) else { return };
        if self.dl_busy {
            return;
        }
        let dir = PathBuf::from(crate::engine::engines_dir());
        crate::engine::engine().shutdown();
        let r = if it.file.is_empty() { std::fs::remove_dir_all(dir.join("maia")) } else { std::fs::remove_file(dir.join(it.file)) };
        self.dl_text = match r {
            Ok(()) => format!("{}: {}", it.name, self.x("deleted")),
            Err(e) => {
                logf(&format!("delete {}: {}", it.name, e));
                format!("{}: {}", it.name, self.x("export-fail"))
            }
        };
        self.restart_search();
        self.refresh();
    }

    /// Opens the project page a file comes from.
    pub fn store_source(&mut self, i: usize) {
        let Some(it) = CATALOG.get(i) else { return };
        let url = format!("{}{}", GH, it.repo);
        #[cfg(windows)]
        let r = std::process::Command::new("explorer").arg(&url).spawn();
        #[cfg(not(windows))]
        let r = std::process::Command::new("xdg-open").arg(&url).spawn();
        if r.is_err() {
            self.toast(&url);
        }
    }

    pub fn store_rows(&self) -> ModelRc<DlRow> {
        let rows: Vec<DlRow> = CATALOG
            .iter()
            .map(|it| DlRow {
                name: it.name.into(),
                source: format!("github.com/{}  ·  {}", it.repo, it.note).into(),
                size: {
                    let mb = std::fs::metadata(PathBuf::from(crate::engine::engines_dir()).join(it.file)).ok().filter(|m| m.is_file()).map(|m| m.len() / 1_000_000);
                    mb.map(|n| format!("{} MB", n)).unwrap_or_default().into()
                },
                remove: if self.installed(it) { self.x("delete").into() } else { "".into() },
                button: self.x(if self.installed(it) { "dl-again" } else { "dl-get" }).into(),
            })
            .collect();
        ModelRc::new(VecModel::from(rows))
    }

    pub fn categories(&self, query: &str) -> ModelRc<CatRow> {
        let q = query.trim().to_lowercase();
        let rows: Vec<CatRow> = (1..=8)
            .filter_map(|id| {
                let title: SharedString = self.x(&format!("cat{}", id)).into();
                let sub: SharedString = self.x(&format!("cat{}-sub", id)).into();
                (q.is_empty() || title.to_lowercase().contains(&q) || sub.to_lowercase().contains(&q)).then_some(CatRow { id, title, sub })
            })
            .collect();
        ModelRc::new(VecModel::from(rows))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn unpacking_never_leaves_the_target_folder() {
        let dir = std::env::temp_dir().join("cfp-unpack");
        std::fs::create_dir_all(&dir).unwrap();
        let zip = dir.join("t.zip");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&zip).unwrap());
        z.start_file("../../evil.txt", zip::write::SimpleFileOptions::default()).unwrap();
        z.finish().unwrap();
        assert_eq!(super::unpack(&zip, &dir, |n| Some(n.to_string())).unwrap(), 1);
        assert!(dir.join("evil.txt").is_file());
        let _ = std::fs::remove_dir_all(dir);
    }
}
