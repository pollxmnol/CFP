// Local archive of reviewed games (User/archive.json).
//
// A review is worth keeping: the PGN plus the grade counts and accuracy of
// both players, so the list can show a summary without re-running the engine.

use parking_lot::Mutex;
use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::logf;

struct Store {
    loaded: bool,
    games: Vec<Value>,
}

static STORE: LazyLock<Mutex<Store>> = LazyLock::new(|| Mutex::new(Store { loaded: false, games: vec![] }));

fn archive_path() -> PathBuf {
    PathBuf::from(crate::user_dir()).join("archive.json")
}

fn load_into(store: &mut Store) {
    if store.loaded {
        return;
    }
    store.loaded = true;
    let path = archive_path();
    match std::fs::read_to_string(&path) {
        Ok(txt) => match serde_json::from_str::<Value>(&txt) {
            Ok(v) => {
                if let Some(arr) = v.get("games").and_then(|g| g.as_array()) {
                    store.games = arr.clone();
                }
            }
            Err(e) => logf(&format!("archive.json parse: {}", e)),
        },
        Err(_) => {}
    }
}

fn persist(store: &Store) {
    let path = archive_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let body = json!({ "version": 1, "games": store.games });
    let tmp = path.with_extension("json.tmp");
    if let Ok(txt) = serde_json::to_string(&body) {
        if std::fs::write(&tmp, txt).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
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
    persist(&store);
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
