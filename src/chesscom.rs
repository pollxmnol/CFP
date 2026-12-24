// Chess.com public API client (read-only) with a small in-memory cache.
//
//   GET https://api.chess.com/pub/player/{user}
//   GET https://api.chess.com/pub/player/{user}/stats
//   GET https://api.chess.com/pub/player/{user}/games/archives
//   GET https://api.chess.com/pub/player/{user}/games/{YYYY}/{MM}
//
// Everything is cached for a few minutes so flipping between pages doesn't
// hammer their servers.

use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

struct Cache<T> {
    map: Mutex<HashMap<String, (Instant, T)>>,
    ttl: Duration,
}

impl<T: Clone> Cache<T> {
    fn new(ttl: Duration) -> Self {
        Cache { map: Mutex::new(HashMap::new()), ttl }
    }
    fn get(&self, k: &str) -> Option<T> {
        let m = self.map.lock();
        m.get(k).and_then(|(t, v)| if t.elapsed() < self.ttl { Some(v.clone()) } else { None })
    }
    fn put(&self, k: &str, v: T) {
        self.map.lock().insert(k.to_string(), (Instant::now(), v));
    }
}

pub struct ChessCom {
    agent: ureq::Agent,
    profile: Cache<Value>,
    stats: Cache<Value>,
    archives: Cache<Vec<String>>,
    month: Cache<Vec<Value>>,
    // short-lived caches used by the live watcher
    online: Cache<bool>,
    ongoing: Cache<Vec<Value>>,
    month_live: Cache<Vec<Value>>,
}

static CLIENT: LazyLock<ChessCom> = LazyLock::new(|| ChessCom {
    agent: ureq::AgentBuilder::new()
        .user_agent("CFP/1.4 (desktop chess analysis app)")
        .timeout(Duration::from_secs(20))
        .build(),
    profile: Cache::new(Duration::from_secs(600)),
    stats: Cache::new(Duration::from_secs(600)),
    archives: Cache::new(Duration::from_secs(600)),
    month: Cache::new(Duration::from_secs(1800)),
    online: Cache::new(Duration::from_secs(12)),
    ongoing: Cache::new(Duration::from_secs(12)),
    month_live: Cache::new(Duration::from_secs(20)),
});

pub fn client() -> &'static ChessCom {
    &CLIENT
}

#[derive(Debug)]
pub enum ApiError {
    NotFound,
    RateLimited,
    Network(String),
}

impl ApiError {
    pub fn code(&self) -> &'static str {
        match self {
            ApiError::NotFound => "not_found",
            ApiError::RateLimited => "rate_limited",
            ApiError::Network(_) => "network",
        }
    }
    pub fn message(&self) -> String {
        match self {
            ApiError::NotFound => "player not found".into(),
            ApiError::RateLimited => "chess.com is limiting requests, try again in a minute".into(),
            ApiError::Network(s) => s.clone(),
        }
    }
}

impl ChessCom {
    fn get_json(&self, url: &str) -> Result<Value, ApiError> {
        match self.agent.get(url).call() {
            Ok(resp) => resp
                .into_json::<Value>()
                .map_err(|e| ApiError::Network(e.to_string())),
            Err(ureq::Error::Status(404, _)) => Err(ApiError::NotFound),
            Err(ureq::Error::Status(429, _)) => Err(ApiError::RateLimited),
            Err(ureq::Error::Status(code, _)) => Err(ApiError::Network(format!("HTTP {}", code))),
            Err(ureq::Error::Transport(t)) => Err(ApiError::Network(t.to_string())),
        }
    }

    pub fn profile(&self, username: &str) -> Result<Value, ApiError> {
        let u = norm(username);
        if let Some(v) = self.profile.get(&u) {
            return Ok(v);
        }
        let v = self.get_json(&format!("{}/pub/player/{}", self.base(), u))?;
        self.profile.put(&u, v.clone());
        Ok(v)
    }

    pub fn stats(&self, username: &str) -> Result<Value, ApiError> {
        let u = norm(username);
        if let Some(v) = self.stats.get(&u) {
            return Ok(v);
        }
        let v = self.get_json(&format!("{}/pub/player/{}/stats", self.base(), u))?;
        self.stats.put(&u, v.clone());
        Ok(v)
    }

    pub fn archives(&self, username: &str) -> Result<Vec<String>, ApiError> {
        let u = norm(username);
        if let Some(v) = self.archives.get(&u) {
            return Ok(v);
        }
        let v = self.get_json(&format!("{}/pub/player/{}/games/archives", self.base(), u))?;
        let list: Vec<String> = v
            .get("archives")
            .and_then(|a| a.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
            .unwrap_or_default();
        self.archives.put(&u, list.clone());
        Ok(list)
    }

    pub fn month_games(&self, url: &str) -> Result<Vec<Value>, ApiError> {
        if let Some(v) = self.month.get(url) {
            return Ok(v);
        }
        let v = self.get_json(url)?;
        let list: Vec<Value> = v
            .get("games")
            .and_then(|g| g.as_array())
            .cloned()
            .unwrap_or_default();
        self.month.put(url, list.clone());
        Ok(list)
    }

    /// List games for a player, newest first.
    /// class: "all" | "rapid" | "blitz" | "bullet" | "daily" (comma separated ok)
    /// result: "all" | "win" | "loss" | "draw" (from the player's point of view)
    pub fn games(
        &self,
        username: &str,
        limit: usize,
        offset: usize,
        class: &str,
        result: &str,
    ) -> Result<Value, ApiError> {
        let u = norm(username);
        let archives = self.archives(&u)?;
        if archives.is_empty() {
            return Ok(json!({"ok": true, "username": u, "total": 0, "items": [], "hasMore": false}));
        }
        let classes: Vec<String> = class
            .to_lowercase()
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && s != "all")
            .collect();
        let want = result.to_lowercase();
        let mut items: Vec<Value> = Vec::new();
        let mut skipped = 0usize;
        let mut total = 0usize;
        let mut exhausted = true;

        'outer: for url in archives.iter().rev() {
            // A month can be listed but still be empty/unavailable (Chess.com
            // returns 404 for it now and then) — skip it instead of failing
            // the whole request.
            let games = match self.month_games(url) {
                Ok(g) => g,
                Err(ApiError::NotFound) => continue,
                Err(e) => return Err(e),
            };
            for g in games.iter().rev() {
                // newest first inside the month as well
                let g = match compact_game(g, &u) {
                    Some(g) => g,
                    None => continue,
                };
                if !classes.is_empty() {
                    let tc = g["timeClass"].as_str().unwrap_or("").to_string();
                    if !classes.iter().any(|c| *c == tc) {
                        continue;
                    }
                }
                if want != "all" && !want.is_empty() {
                    let r = g["myResult"].as_str().unwrap_or("");
                    if r != want {
                        continue;
                    }
                }
                total += 1;
                if skipped < offset {
                    skipped += 1;
                    continue;
                }
                if items.len() < limit {
                    items.push(g);
                } else {
                    exhausted = false;
                    break 'outer;
                }
            }
        }
        let has_more = !exhausted || total > offset + items.len();
        Ok(json!({
            "ok": true,
            "username": u,
            "total": total,
            "shown": items.len(),
            "items": items,
            "hasMore": has_more
        }))
    }

    // ---------------------------------------------------------------
    // live watcher: online state, games in progress, newest finished games
    // ---------------------------------------------------------------

    fn base(&self) -> String {
        std::env::var("CFP_CHESSCOM_BASE").unwrap_or_else(|_| "https://api.chess.com".to_string())
    }

    /// `GET /pub/player/{user}/is-online` → simple boolean.
    pub fn online(&self, username: &str) -> Result<bool, ApiError> {
        let u = norm(username);
        if let Some(v) = self.online.get(&u) {
            return Ok(v);
        }
        let v = self.get_json(&format!("{}/pub/player/{}/is-online", self.base(), u))?;
        let on = v.get("online").and_then(|x| x.as_bool()).unwrap_or(false);
        self.online.put(&u, on);
        Ok(on)
    }

    /// Games the player is in right now (mostly daily chess, where chess.com
    /// publishes the moves so far; live games carry no PGN until they finish).
    pub fn ongoing(&self, username: &str) -> Result<Vec<Value>, ApiError> {
        let u = norm(username);
        if let Some(v) = self.ongoing.get(&u) {
            return Ok(v);
        }
        let v = self.get_json(&format!("{}/pub/player/{}/games", self.base(), u))?;
        let list: Vec<Value> = v
            .get("games")
            .and_then(|g| g.as_array())
            .map(|a| a.iter().map(|g| compact_live(g, &u)).collect())
            .unwrap_or_default();
        self.ongoing.put(&u, list.clone());
        Ok(list)
    }

    /// Games of the newest months, with a short cache so a game that just
    /// ended shows up within ~20 s instead of the usual 30 min.
    fn month_games_live(&self, url: &str) -> Result<Vec<Value>, ApiError> {
        if let Some(v) = self.month_live.get(url) {
            return Ok(v);
        }
        let v = self.get_json(url)?;
        let list: Vec<Value> = v
            .get("games")
            .and_then(|g| g.as_array())
            .cloned()
            .unwrap_or_default();
        self.month_live.put(url, list.clone());
        Ok(list)
    }

    /// Everything the live tab needs in one round-trip.
    pub fn live(&self, username: &str) -> Result<Value, ApiError> {
        let u = norm(username);
        let profile = self.profile(&u)?;
        let stats = self.stats(&u).unwrap_or_else(|_| json!({}));
        let ratings = json!({
            "rapid": stats.get("chess_rapid").and_then(|v| v.get("last")).cloned(),
            "blitz": stats.get("chess_blitz").and_then(|v| v.get("last")).cloned(),
            "bullet": stats.get("chess_bullet").and_then(|v| v.get("last")).cloned(),
            "daily": stats.get("chess_daily").and_then(|v| v.get("last")).cloned(),
        });
        let online = self.online(&u).unwrap_or(false);
        let ongoing = self.ongoing(&u).unwrap_or_default();
        let mut recent: Vec<Value> = Vec::new();
        let mut partial = false;
        match self.archives(&u) {
            Ok(list) => {
                for url in list.iter().rev().take(2) {
                    match self.month_games_live(url) {
                        Ok(games) => {
                            // newest first, so the cap keeps the latest games
                            for g in games.iter().rev() {
                                if let Some(c) = compact_game(g, &u) {
                                    recent.push(c);
                                }
                                if recent.len() >= 40 {
                                    break;
                                }
                            }
                        }
                        Err(ApiError::NotFound) => {}
                        Err(_) => partial = true,
                    }
                }
            }
            Err(_) => partial = true,
        }
        recent.sort_by_key(|g| g.get("endTime").and_then(|v| v.as_u64()).unwrap_or(0));
        recent.reverse();
        recent.truncate(6);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Ok(json!({
            "ok": true,
            "username": u,
            "online": online,
            "profile": profile,
            "ratings": ratings,
            "ongoing": ongoing,
            "recent": recent,
            "partial": partial,
            "now": now,
        }))
    }
}

fn compact_live(g: &Value, username: &str) -> Value {
    let white = g.get("white").cloned().unwrap_or_else(|| json!({}));
    let black = g.get("black").cloned().unwrap_or_else(|| json!({}));
    let wuser = white.get("username").and_then(|v| v.as_str()).unwrap_or("");
    let buser = black.get("username").and_then(|v| v.as_str()).unwrap_or("");
    let my_color = if buser.eq_ignore_ascii_case(username) { "black" } else { "white" };
    let pgn = g.get("pgn").and_then(|v| v.as_str()).unwrap_or("");
    json!({
        "uuid": g.get("uuid").and_then(|v| v.as_str()).unwrap_or(""),
        "url": g.get("url").and_then(|v| v.as_str()).unwrap_or(""),
        "pgn": pgn,
        "timeClass": g.get("time_class").and_then(|v| v.as_str()).unwrap_or(""),
        "timeControl": g.get("time_control").and_then(|v| v.as_str()).unwrap_or(""),
        "rated": g.get("rated").and_then(|v| v.as_bool()).unwrap_or(false),
        "isLive": g.get("isLive").and_then(|v| v.as_bool()).unwrap_or(false),
        "white": {
            "username": wuser,
            "rating": white.get("rating").and_then(|v| v.as_i64()).unwrap_or(0),
        },
        "black": {
            "username": buser,
            "rating": black.get("rating").and_then(|v| v.as_i64()).unwrap_or(0),
        },
        "myColor": my_color,
        "startTime": g.get("start_time").and_then(|v| v.as_u64()).unwrap_or(0),
        "lastActivity": g.get("last_activity").and_then(|v| v.as_u64()).unwrap_or(0),
    })
}

pub fn norm(username: &str) -> String {
    username.trim().trim_start_matches('@').to_lowercase()
}

fn compact_game(g: &Value, username: &str) -> Option<Value> {
    let white = g.get("white")?.clone();
    let black = g.get("black")?.clone();
    let wuser = white.get("username").and_then(|v| v.as_str()).unwrap_or("");
    let buser = black.get("username").and_then(|v| v.as_str()).unwrap_or("");
    let my_color = if wuser.eq_ignore_ascii_case(username) {
        "white"
    } else if buser.eq_ignore_ascii_case(username) {
        "black"
    } else {
        "white"
    };
    let my_result = if my_color == "white" {
        white.get("result").and_then(|v| v.as_str()).unwrap_or("")
    } else {
        black.get("result").and_then(|v| v.as_str()).unwrap_or("")
    };
    let my_result = match my_result {
        "win" => "win",
        "agreed" | "repetition" | "stalemate" | "insufficient" | "50move" | "timevsinsufficient" => "draw",
        _ => "loss",
    };
    let pgn = g.get("pgn").and_then(|v| v.as_str()).unwrap_or("");
    let opening = pgn_header(pgn, "ECOUrl")
        .map(|u| {
            u.rsplit('/')
                .next()
                .unwrap_or("")
                .replace('-', " ")
                .replace("%20", " ")
        })
        .filter(|s| !s.is_empty())
        .or_else(|| pgn_header(pgn, "Opening"))
        .unwrap_or_default();
    let eco = pgn_header(pgn, "ECO").unwrap_or_default();
    let end_time = g.get("end_time").and_then(|v| v.as_u64()).unwrap_or(0);
    Some(json!({
        "uuid": g.get("uuid").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        "url": g.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        "pgn": pgn,
        "timeClass": g.get("time_class").and_then(|v| v.as_str()).unwrap_or(""),
        "timeControl": g.get("time_control").and_then(|v| v.as_str()).unwrap_or(""),
        "rated": g.get("rated").and_then(|v| v.as_bool()).unwrap_or(false),
        "rules": g.get("rules").and_then(|v| v.as_str()).unwrap_or("chess"),
        "white": {
            "username": wuser,
            "rating": white.get("rating").and_then(|v| v.as_i64()).unwrap_or(0),
            "result": white.get("result").and_then(|v| v.as_str()).unwrap_or(""),
        },
        "black": {
            "username": buser,
            "rating": black.get("rating").and_then(|v| v.as_i64()).unwrap_or(0),
            "result": black.get("result").and_then(|v| v.as_str()).unwrap_or(""),
        },
        "myColor": my_color,
        "myResult": my_result,
        "endTime": end_time,
        "date": fmt_date(end_time),
        "opening": opening,
        "eco": eco
    }))
}

pub fn pgn_header(pgn: &str, key: &str) -> Option<String> {
    let pat = format!("[{} \"", key);
    let i = pgn.find(&pat)?;
    let rest = &pgn[i + pat.len()..];
    let j = rest.find('"')?;
    Some(rest[..j].to_string())
}

/// unix seconds → "YYYY-MM-DD" (UTC)
pub fn fmt_date(secs: u64) -> String {
    if secs == 0 {
        return String::new();
    }
    let days = (secs / 86400) as i64;
    let (y, m, d) = civil_from_days(days);
    format!("{:04}-{:02}-{:02}", y, m, d)
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    // Howard Hinnant's algorithm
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_conversion() {
        assert_eq!(fmt_date(0), "");
        assert_eq!(fmt_date(1767225600), "2026-01-01"); // 2026-01-01T00:00:00Z
        assert_eq!(fmt_date(1735603200), "2024-12-31");
    }

    #[test]
    fn pgn_headers_are_read() {
        let pgn = "[Event \"Live Chess\"]\n[White \"Hikaru\"]\n[Black \"Danya\"]\n[Result \"1-0\"]\n";
        assert_eq!(pgn_header(pgn, "White").as_deref(), Some("Hikaru"));
        assert_eq!(pgn_header(pgn, "Result").as_deref(), Some("1-0"));
        assert_eq!(pgn_header(pgn, "Missing"), None);
    }

    #[test]
    fn usernames_are_normalised() {
        assert_eq!(norm("  @MagnusCarlsen "), "magnuscarlsen");
    }
}
