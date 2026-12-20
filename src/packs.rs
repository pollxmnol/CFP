// Asset packs: piece sets, sound sets and board themes live in .zip files.
//   Pieces/<id>.zip  -> wp.svg ... bk.svg   (+ pack.json {"name": ...})
//   Sounds/<id>.zip  -> move.wav capture.wav check.wav castle.wav promote.wav
//                       game-start.wav game-end.wav illegal.wav
//   Boards/<id>.zip  -> board.json {"name","light","dark","image"?} (+ board.jpg/png)
// "default.zip" is the built-in look. Loose files in the folder still work as a
// fallback ("default") so old installs keep running.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use parking_lot::Mutex;

#[derive(Clone, Debug)]
pub struct PackInfo {
    pub id: String,
    pub name: String,
}

fn read_entry(zip: &Path, name: &str) -> Option<Vec<u8>> {
    let f = std::fs::File::open(zip).ok()?;
    let mut z = zip::ZipArchive::new(f).ok()?;
    let mut e = z.by_name(name).ok()?;
    let mut v = Vec::new();
    e.read_to_end(&mut v).ok()?;
    Some(v)
}

fn json_name(zip: &Path, file: &str) -> Option<String> {
    let b = read_entry(zip, file)?;
    let v: serde_json::Value = serde_json::from_slice(&b).ok()?;
    v.get("name").and_then(|n| n.as_str()).map(|s| s.to_string())
}

/// Packs available in `<root>/<kind>` (kind = "Pieces" | "Sounds" | "Boards"), default first.
pub fn list(root: &str, kind: &str) -> Vec<PackInfo> {
    let meta = if kind == "Boards" { "board.json" } else { "pack.json" };
    let mut v: Vec<PackInfo> = vec![];
    if let Ok(rd) = std::fs::read_dir(format!("{}/{}", root, kind)) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()).map(|x| x.eq_ignore_ascii_case("zip")) != Some(true) {
                continue;
            }
            if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                let name = json_name(&p, meta).unwrap_or_else(|| stem.to_string());
                v.push(PackInfo { id: stem.to_string(), name });
            }
        }
    }
    if v.is_empty() {
        v.push(PackInfo { id: "default".into(), name: "Default".into() });
    }
    v.sort_by(|a, b| (a.id != "default", a.name.to_lowercase()).cmp(&(b.id != "default", b.name.to_lowercase())));
    v
}

fn pack_path(root: &str, kind: &str, id: &str) -> PathBuf {
    PathBuf::from(format!("{}/{}/{}.zip", root, kind, id))
}

fn cache_dir(kind: &str, id: &str) -> PathBuf {
    PathBuf::from(format!("{}/cache/{}/{}", crate::user_dir(), kind.to_lowercase(), id))
}

/// Extracts every entry of the zip into the cache folder (once per pack version).
fn extract(zip: &Path, dest: &Path) -> bool {
    let stamp = dest.join(".stamp");
    let mtime = std::fs::metadata(zip).and_then(|m| m.modified()).ok();
    let want = format!("{:?}", mtime);
    if std::fs::read_to_string(&stamp).ok().as_deref() == Some(want.as_str()) {
        return true;
    }
    let _ = std::fs::remove_dir_all(dest);
    if std::fs::create_dir_all(dest).is_err() {
        return false;
    }
    let f = match std::fs::File::open(zip) {
        Ok(f) => f,
        Err(_) => return false,
    };
    let mut z = match zip::ZipArchive::new(f) {
        Ok(z) => z,
        Err(_) => return false,
    };
    for i in 0..z.len() {
        if let Ok(mut e) = z.by_index(i) {
            let name = e.name().replace('\\', "/");
            if name.contains("..") || name.ends_with('/') {
                continue;
            }
            let out = dest.join(name.rsplit('/').next().unwrap_or(&name));
            let mut buf = Vec::new();
            if e.read_to_end(&mut buf).is_ok() {
                let _ = std::fs::write(out, buf);
            }
        }
    }
    let _ = std::fs::write(stamp, want);
    true
}

/// Folder that holds wp.svg ... bk.svg for the chosen piece pack.
pub fn piece_dir(root: &str, id: &str) -> PathBuf {
    let z = pack_path(root, "Pieces", id);
    if z.exists() {
        let d = cache_dir("pieces", id);
        if extract(&z, &d) {
            return d;
        }
    }
    PathBuf::from(format!("{}/Pieces", root)) // loose files (old layout)
}

type SoundMap = HashMap<String, &'static [u8]>;
static SOUND_CACHE: LazyLock<Mutex<HashMap<String, Arc<SoundMap>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Sounds of a pack, decoded once and kept for the whole run (PlaySound reads
/// them straight from memory while they play).
pub fn sounds(root: &str, id: &str) -> Arc<SoundMap> {
    if let Some(m) = SOUND_CACHE.lock().get(id) {
        return m.clone();
    }
    let mut m: SoundMap = HashMap::new();
    let z = pack_path(root, "Sounds", id);
    if z.exists() {
        if let Ok(f) = std::fs::File::open(&z) {
            if let Ok(mut a) = zip::ZipArchive::new(f) {
                for i in 0..a.len() {
                    if let Ok(mut e) = a.by_index(i) {
                        let n = e.name().to_string();
                        if let Some(stem) = n.strip_suffix(".wav") {
                            let mut b = Vec::new();
                            if e.read_to_end(&mut b).is_ok() {
                                m.insert(stem.to_string(), Box::leak(b.into_boxed_slice()));
                            }
                        }
                    }
                }
            }
        }
    } else if let Ok(rd) = std::fs::read_dir(format!("{}/Sounds", root)) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) == Some("wav") {
                if let (Some(stem), Ok(b)) = (p.file_stem().and_then(|s| s.to_str()), std::fs::read(&p)) {
                    m.insert(stem.to_string(), Box::leak(b.into_boxed_slice()));
                }
            }
        }
    }
    let a = Arc::new(m);
    SOUND_CACHE.lock().insert(id.to_string(), a.clone());
    a
}

#[derive(Clone, Debug)]
pub struct Board {
    pub light: String,
    pub dark: String,
    pub image: Option<PathBuf>,
}

fn hex_ok(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

pub fn board(root: &str, id: &str) -> Board {
    let z = pack_path(root, "Boards", id);
    let mut b = Board { light: "#e8e2d6".into(), dark: "#7d9b7a".into(), image: None };
    if let Some(bytes) = read_entry(&z, "board.json") {
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) {
            if let Some(l) = v.get("light").and_then(|x| x.as_str()).filter(|s| hex_ok(s)) {
                b.light = l.to_string();
            }
            if let Some(d) = v.get("dark").and_then(|x| x.as_str()).filter(|s| hex_ok(s)) {
                b.dark = d.to_string();
            }
            if let Some(img) = v.get("image").and_then(|x| x.as_str()) {
                let d = cache_dir("boards", id);
                if extract(&z, &d) {
                    let p = d.join(img.rsplit('/').next().unwrap_or(img));
                    if p.exists() {
                        b.image = Some(p);
                    }
                }
            }
        }
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn lists_extracts_and_reads_packs() {
        let root = std::env::temp_dir().join(format!("cfp-packs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Boards")).unwrap();
        std::fs::create_dir_all(root.join("Sounds")).unwrap();
        let mk = |p: PathBuf, files: &[(&str, &[u8])]| {
            let mut z = zip::ZipWriter::new(std::fs::File::create(p).unwrap());
            for (n, b) in files {
                z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
                z.write_all(b).unwrap();
            }
            z.finish().unwrap();
        };
        mk(root.join("Boards/default.zip"), &[("board.json", br##"{"name":"Default","light":"#ffffff","dark":"#000000"}"##)]);
        mk(root.join("Boards/wood.zip"), &[("board.json", br##"{"name":"Wood","light":"#eeeeee","dark":"#111111","image":"b.jpg"}"##), ("b.jpg", b"jpgdata")]);
        mk(root.join("Sounds/default.zip"), &[("move.wav", b"RIFFxxxx"), ("pack.json", br#"{"name":"Std"}"#)]);
        let l = list(root.to_str().unwrap(), "Boards");
        assert_eq!(l[0].id, "default");
        assert_eq!(l[1].name, "Wood");
        let b = board(root.to_str().unwrap(), "default");
        assert_eq!((b.light.as_str(), b.dark.as_str()), ("#ffffff", "#000000"));
        let s = sounds(root.to_str().unwrap(), "default");
        assert_eq!(s.get("move").map(|x| x.len()), Some(8));
        let _ = std::fs::remove_dir_all(&root);
    }
}
