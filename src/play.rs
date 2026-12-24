//! Puzzles, endgame practice, PGN file browser, tournament, update check.

use std::time::Duration;

use serde_json::{json, Value};
use shakmaty::Color;
use slint::{ModelRc, SharedString, VecModel};

use crate::app::{App, Mode};
use crate::game::Game;
use crate::{user_dir, with_app};

const PUZZLES: &str = include_str!("../tools/puzzles.jsonl");
const REPO: &str = "pollxmnol/CFP";

/// (name key, position): the user plays the side to move against the full engine.
const ENDGAMES: [(&str, &str); 6] = [
    ("end-kq", "4k3/8/8/8/8/8/8/3QK3 w - - 0 1"),
    ("end-kr", "4k3/8/8/8/8/8/8/R3K3 w - - 0 1"),
    ("end-kp", "4k3/8/4K3/4P3/8/8/8/8 w - - 0 1"),
    ("end-bb", "4k3/8/8/8/8/8/8/2B1KB2 w - - 0 1"),
    ("end-lucena", "1K1k4/1P6/8/8/8/8/r7/2R5 w - - 0 1"),
    ("end-philidor", "4k3/8/r7/4PK2/8/8/8/7R b - - 0 1"),
];

fn profile() -> Value {
    std::fs::read_to_string(format!("{}/profile.json", user_dir())).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| json!({}))
}

fn save_profile(p: &Value) {
    let _ = std::fs::write(format!("{}/profile.json", user_dir()), p.to_string());
}

/// Splits a PGN file into (title, game text).
pub fn split_pgn(text: &str) -> Vec<(String, String)> {
    let mut games: Vec<String> = vec![];
    let mut moves_seen = true;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let tag = line.starts_with('[') && line.trim_end().ends_with("\"]");
        if tag && moves_seen {
            games.push(String::new());
            moves_seen = false;
        } else if !tag && !line.trim().is_empty() {
            moves_seen = true;
        }
        if let Some(g) = games.last_mut() {
            g.push_str(line);
            g.push('\n');
        }
    }
    games
        .into_iter()
        .map(|g| {
            let tag = |k: &str| g.lines().find_map(|l| l.strip_prefix(&format!("[{} \"", k)).and_then(|r| r.trim_end().strip_suffix("\"]"))).unwrap_or("?").to_string();
            (format!("{} – {}  {}  {} {}", tag("White"), tag("Black"), tag("Result"), tag("ECO"), tag("Date")), g)
        })
        .collect()
}

/// True if release tag `tag` ("v2.6.0") is newer than `current`.
pub fn newer(tag: &str, current: &str) -> bool {
    let parts = |s: &str| s.trim_start_matches(['v', 'V']).split('.').map(|p| p.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>();
    parts(tag) > parts(current)
}

pub fn check_update() {
    std::thread::spawn(|| {
        let found = ureq::get(&format!("https://api.github.com/repos/{}/releases/latest", REPO))
            .set("User-Agent", "CFP")
            .timeout(Duration::from_secs(10))
            .call()
            .ok()
            .and_then(|r| r.into_json::<Value>().ok())
            .and_then(|v| v["tag_name"].as_str().map(str::to_string))
            .filter(|tag| newer(tag, env!("CARGO_PKG_VERSION")));
        if let Some(tag) = found {
            let _ = slint::invoke_from_event_loop(move || {
                with_app(|a| {
                    a.update_tag = tag;
                    a.refresh();
                });
            });
        }
    });
}

impl App {
    /// Only opens the release page; nothing is downloaded or run by the app.
    pub fn open_update(&mut self) {
        let url = format!("https://github.com/{}/releases/latest", REPO);
        #[cfg(windows)]
        let r = std::process::Command::new("explorer").arg(&url).spawn();
        #[cfg(not(windows))]
        let r = std::process::Command::new("xdg-open").arg(&url).spawn();
        if r.is_err() {
            self.toast(&url);
        }
    }

    fn busy_elsewhere(&self) -> bool {
        self.net.is_some() || self.review_busy || self.drill.is_some() || crate::lichess::LIVE.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// A puzzle close to the player's puzzle rating.
    pub fn puzzle_next(&mut self) {
        if self.busy_elsewhere() {
            return;
        }
        let elo = profile()["puzzleElo"].as_i64().unwrap_or(1000);
        let mut near: Vec<Value> = PUZZLES.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        near.sort_by_key(|p| (p["rating"].as_i64().unwrap_or(1000) - elo).abs());
        near.truncate(25);
        if near.is_empty() {
            return;
        }
        let p = &near[(crate::strength::roll() * near.len() as f64) as usize % near.len()];
        let Ok(mut g) = Game::from_fen(p["fen"].as_str().unwrap_or("")) else { return };
        let user = g.turn();
        for m in p["moves"].as_array().into_iter().flatten() {
            if g.play_uci(m.as_str().unwrap_or("")).is_err() {
                return;
            }
        }
        self.new_game_state(g);
        self.mode = Mode::Free;
        self.clock = None;
        self.auto_flip = false;
        self.progress.puzzle = Some((p["rating"].as_i64().unwrap_or(1000) as i32, false));
        self.tab = 0;
        self.start_train(user, false);
        self.refresh();
    }

    /// Call when the puzzle line is complete.
    pub fn puzzle_solved(&mut self) {
        let Some((rating, missed)) = self.progress.puzzle.take() else { return };
        let mut p = profile();
        let old = p["puzzleElo"].as_i64().unwrap_or(1000) as i32;
        let new = crate::profile::rate(old, rating, if missed { 0.0 } else { 1.0 }, 100);
        p["puzzleElo"] = new.into();
        save_profile(&p);
        let msg = format!("{} {} → {}", self.x("puzzle-elo"), old, new);
        self.toast(&msg);
    }

    fn start_vs(&mut self, g: Game, bot: usize) {
        let human = g.turn();
        self.new_game_state(g);
        self.mode = Mode::Bot(bot, human);
        self.flipped = human == Color::Black;
        self.clock = None;
        self.auto_flip = false;
        self.tab = 0;
        self.restart_search();
        self.refresh();
    }

    pub fn endgame_next(&mut self) {
        if self.busy_elsewhere() || self.bots.is_empty() {
            return;
        }
        let (name, fen) = ENDGAMES[self.endgame % ENDGAMES.len()];
        let Ok(g) = Game::from_fen(fen) else { return };
        self.endgame += 1;
        self.bots[0].elo = crate::strength::FULL;
        self.start_vs(g, 0);
        let msg = self.x(name);
        self.toast(msg);
    }

    /// Three rounds against opponents around the player's rating, colours alternating.
    pub fn tournament_play(&mut self) {
        if self.busy_elsewhere() || self.bots.len() < 4 {
            return;
        }
        let mut p = profile();
        let round = p["tour"]["round"].as_u64().unwrap_or(3);
        if round >= 3 {
            let elo = p["elo"].as_i64().unwrap_or(800) as i32;
            let mut used: Vec<usize> = vec![];
            for target in [elo - 150, elo, elo + 150] {
                if let Some(i) = (1..self.bots.len()).filter(|i| !used.contains(i)).min_by_key(|i| (self.bots[*i].elo - target).abs()) {
                    used.push(i);
                }
            }
            let names: Vec<&str> = used.iter().map(|i| self.bots[*i].name.as_str()).collect();
            p["tour"] = json!({"bots": names, "round": 0, "score": 0.0, "log": []});
            save_profile(&p);
        }
        let round = p["tour"]["round"].as_u64().unwrap_or(0) as usize;
        let Some(bot) = self.bots.iter().position(|b| p["tour"]["bots"][round] == b.name.as_str()) else {
            p["tour"] = Value::Null;
            return save_profile(&p);
        };
        let human = if round % 2 == 1 { Color::Black } else { Color::White };
        self.new_game_state(Game::new());
        self.mode = Mode::Bot(bot, human);
        self.flipped = human == Color::Black;
        self.clock = None;
        self.auto_flip = false;
        self.tab = 0;
        self.restart_search();
        self.progress.tournament = true;
        self.refresh();
    }

    /// Record the result of a finished tournament game.
    pub fn tournament_result(&mut self, result: f64, opponent: &str) {
        let mut p = profile();
        let round = p["tour"]["round"].as_u64().unwrap_or(3);
        if round >= 3 || p["tour"]["bots"][round as usize] != opponent {
            return;
        }
        let score = p["tour"]["score"].as_f64().unwrap_or(0.0) + result;
        p["tour"]["score"] = score.into();
        p["tour"]["round"] = (round + 1).into();
        let mark = if result == 1.0 { "1" } else if result == 0.0 { "0" } else { "½" };
        if let Some(log) = p["tour"]["log"].as_array_mut() {
            log.push(format!("{}: {}", opponent, mark).into());
        }
        save_profile(&p);
    }

    pub fn tournament_text(&self) -> String {
        let p = profile();
        let Some(log) = p["tour"]["log"].as_array() else { return String::new() };
        if log.is_empty() {
            return String::new();
        }
        let rows: Vec<&str> = log.iter().filter_map(|v| v.as_str()).collect();
        format!("🏆 {}/3  ·  {}", p["tour"]["score"].as_f64().unwrap_or(0.0), rows.join("  ·  "))
    }

    pub fn pgn_open(&mut self) {
        let Some(path) = crate::platform::pick_pgn_open() else { return };
        let ok = std::fs::metadata(&path).map(|m| m.len() < 32 << 20).unwrap_or(false);
        let text = if ok { std::fs::read(&path).ok() } else { None };
        let Some(text) = text else { return self.li_say("export-fail") };
        self.pgn_games = split_pgn(&String::from_utf8_lossy(&text));
        self.pgn_filter.clear();
        self.refresh();
    }

    pub fn pgn_search(&mut self, q: String) {
        self.pgn_filter = q.to_lowercase();
        self.refresh();
    }

    fn pgn_matches(&self) -> impl Iterator<Item = &(String, String)> {
        self.pgn_games.iter().filter(|g| g.0.to_lowercase().contains(&self.pgn_filter)).take(60)
    }

    pub fn pgn_model(&self) -> ModelRc<SharedString> {
        ModelRc::new(VecModel::from(self.pgn_matches().map(|g| SharedString::from(g.0.as_str())).collect::<Vec<_>>()))
    }

    pub fn pgn_pick(&mut self, i: usize) {
        if self.busy_elsewhere() {
            return;
        }
        let Some(text) = self.pgn_matches().nth(i).map(|g| g.1.clone()) else { return };
        let Ok(g) = Game::from_pgn(&text) else { return self.li_say("export-fail") };
        self.new_game_state(g);
        self.mode = Mode::Free;
        self.clock = None;
        self.tab = 2;
        self.restart_search();
        self.refresh();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn splits_pgn_files_and_compares_versions() {
        let g = super::split_pgn("[Event \"a\"]\n[White \"A\"]\n\n1. e4 *\n\n[Event \"b\"]\n\n1. d4 *\n");
        assert_eq!(g.len(), 2);
        assert!(super::newer("v2.10.0", "2.9.1") && !super::newer("v2.5.0", "2.5.0"));
    }

    #[test]
    fn every_bundled_puzzle_is_legal() {
        for line in super::PUZZLES.lines() {
            let p: serde_json::Value = serde_json::from_str(line).unwrap();
            let mut g = crate::game::Game::from_fen(p["fen"].as_str().unwrap()).unwrap();
            for m in p["moves"].as_array().unwrap() {
                g.play_uci(m.as_str().unwrap()).unwrap();
            }
        }
    }
}
