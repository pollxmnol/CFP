// Local archive of reviewed games (User/archive.json).
//
// A review is worth keeping: the PGN plus the grade counts and accuracy of
// both players, so the list can show a summary without re-running the engine.

use parking_lot::Mutex;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::logf;

#[derive(Default)]
struct Store {
    loaded: bool,
    games: Vec<Value>,
}

static STORE: LazyLock<Mutex<Store>> = LazyLock::new(|| Mutex::new(Store::default()));

fn archive_path() -> PathBuf {
    PathBuf::from(crate::user_dir()).join("archive.json")
}

/// Reads the archive once. A damaged file is copied aside before anything can
/// overwrite it; if it cannot be read or copied, the store stays "not loaded",
/// which blocks all writing (and the next call tries again).
fn load_from(store: &mut Store, path: &Path) {
    if store.loaded {
        return;
    }
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            store.loaded = true;
            return;
        }
        Err(e) => {
            logf(&format!("archive.json read: {}", e));
            return;
        }
    };
    // Notepad may add a byte order mark
    let body = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let games = serde_json::from_slice::<Value>(body).ok().and_then(|v| v.get("games").and_then(|g| g.as_array()).cloned());
    match games {
        Some(g) => store.games = g,
        None => {
            let mut n = now();
            let mut backup = path.with_file_name(format!("archive.damaged-{}.json", n));
            while backup.exists() {
                n += 1;
                backup = path.with_file_name(format!("archive.damaged-{}.json", n));
            }
            if let Err(e) = std::fs::copy(path, &backup) {
                logf(&format!("archive.json is damaged and could not be backed up: {}", e));
                return;
            }
            logf(&format!("archive.json is damaged, copy kept at {}", backup.display()));
        }
    }
    store.loaded = true;
}

fn load_into(store: &mut Store) {
    load_from(store, &archive_path());
}

fn persist(store: &Store) -> bool {
    if !store.loaded {
        return false;
    }
    let path = archive_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let body = json!({ "version": 1, "games": store.games });
    let tmp = path.with_extension("json.tmp");
    let done = serde_json::to_string(&body)
        .map_err(|e| e.to_string())
        .and_then(|txt| std::fs::write(&tmp, txt).and_then(|_| std::fs::rename(&tmp, &path)).map_err(|e| e.to_string()));
    if let Err(e) = &done {
        logf(&format!("archive.json write: {}", e));
    }
    done.is_ok()
}

/// Stable 12-character id for a local game (FNV-1a).
pub fn local_id(key: &str) -> String {
    let h = key.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    format!("l{:011x}", h & 0xfff_ffff_ffff)
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn summary(g: &Value) -> Value {
    let mut m = Map::new();
    for k in [
        "id", "uuid", "url", "player", "white", "black", "whiteRating", "blackRating", "myColor",
        "result", "date", "timeClass", "timeControl", "opening", "eco", "review", "savedAt",
    ] {
        if let Some(v) = g.get(k) {
            m.insert(k.to_string(), v.clone());
        }
    }
    Value::Object(m)
}

/// Store (or replace, when the same game is saved again) a reviewed game.
pub fn save(mut entry: Value) -> Result<Value, String> {
    let obj = entry.as_object_mut().ok_or("entry must be an object")?;
    let uuid = obj.get("uuid").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let player = obj.get("player").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
    if uuid.is_empty() && obj.get("pgn").and_then(|v| v.as_str()).unwrap_or("").is_empty() {
        return Err("nothing to save".into());
    }
    let id = if uuid.is_empty() {
        format!("{}-{}", player, now())
    } else {
        format!("{}-{}", player, &uuid[..uuid.len().min(12)])
    };
    obj.insert("id".to_string(), json!(id));
    obj.insert("savedAt".to_string(), json!(now()));
    if !obj.contains_key("review") {
        obj.insert("review".to_string(), json!({}));
    }
    let entry = entry.clone();

    let mut store = STORE.lock();
    load_into(&mut store);
    if let Some(pos) = store.games.iter().position(|g| g.get("id").and_then(|v| v.as_str()) == Some(id.as_str())) {
        store.games[pos] = entry;
    } else {
        store.games.insert(0, entry);
    }
    if !persist(&store) {
        return Err("archive not writable".into());
    }
    Ok(json!({ "ok": true, "id": id, "count": store.games.len() }))
}

pub fn list(player: &str) -> Value {
    let mut store = STORE.lock();
    load_into(&mut store);
    let want = player.trim().to_lowercase();
    let mut players: Vec<String> = vec![];
    let items: Vec<Value> = store
        .games
        .iter()
        .filter(|g| {
            let p = g.get("player").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
            want.is_empty() || p == want
        })
        .map(|g| {
            let p = g.get("player").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if !p.is_empty() && !players.contains(&p) {
                players.push(p.clone());
            }
            summary(g)
        })
        .collect();
    for g in store.games.iter() {
        let p = g.get("player").and_then(|v| v.as_str()).unwrap_or("").to_string();
        if !p.is_empty() && !players.contains(&p) {
            players.push(p);
        }
    }
    players.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()));
    json!({ "ok": true, "count": items.len(), "items": items, "players": players })
}

pub fn get(id: &str) -> Option<Value> {
    let mut store = STORE.lock();
    load_into(&mut store);
    store
        .games
        .iter()
        .find(|g| g.get("id").and_then(|v| v.as_str()) == Some(id))
        .cloned()
}

pub fn delete(id: &str) -> Value {
    let mut store = STORE.lock();
    load_into(&mut store);
    let before = store.games.len();
    store.games.retain(|g| g.get("id").and_then(|v| v.as_str()) != Some(id));
    let removed = before - store.games.len();
    if removed > 0 {
        persist(&store);
    }
    json!({ "ok": true, "removed": removed, "count": store.games.len() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cfp-arch-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn damaged_file_is_backed_up_first() {
        let d = dir("bad");
        let p = d.join("archive.json");
        std::fs::write(&p, "{\"games\":[{\"id\":\"OLD\"}").unwrap();
        let mut s = Store::default();
        load_from(&mut s, &p);
        assert!(s.loaded && s.games.is_empty());
        let copy = std::fs::read_dir(&d).unwrap().flatten().find(|e| e.file_name().to_string_lossy().starts_with("archive.damaged-")).unwrap();
        assert!(std::fs::read_to_string(copy.path()).unwrap().contains("OLD"));
    }

    #[test]
    fn unreadable_file_blocks_writing() {
        let d = dir("dir");
        let mut s = Store::default();
        load_from(&mut s, &d); // a directory: reading fails, but not with NotFound
        assert!(!s.loaded && !persist(&s));
    }

    #[test]
    fn missing_file_and_byte_order_mark_are_fine() {
        let d = dir("ok");
        let mut s = Store::default();
        load_from(&mut s, &d.join("none.json"));
        assert!(s.loaded && s.games.is_empty());
        let p = d.join("archive.json");
        std::fs::write(&p, "\u{feff}{\"games\":[{\"id\":\"A\"}]}").unwrap();
        let mut s = Store::default();
        load_from(&mut s, &p);
        assert_eq!(s.games.len(), 1);
    }

    #[test]
    fn local_ids_are_stable_and_distinct() {
        assert_eq!(local_id("e2e4"), local_id("e2e4"));
        assert_ne!(local_id("e2e4"), local_id("d2d4"));
        assert_eq!(local_id("e2e4").len(), 12);
    }
}
