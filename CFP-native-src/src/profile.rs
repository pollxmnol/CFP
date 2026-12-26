//! Autosave and resume, the player's own rating, achievements, coordinate drill.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use shakmaty::Color;

use crate::app::{App, Mode};
use crate::game::Game;
use crate::{logf, user_dir};

#[derive(Default)]
pub struct Progress {
    seen: (usize, bool),
    scored: bool,
    /// a hint or takeback was used: the game is not rated
    pub assisted: bool,
    pub puzzle: Option<(i32, bool)>, // rating, missed
    pub tournament: bool,
    pub campaign: bool,
    /// coordinate drill: target square, score, start
    coord: Option<(u8, u32, Instant)>,
}

fn file(name: &str) -> PathBuf {
    PathBuf::from(user_dir()).join(name)
}

fn read(name: &str) -> Value {
    std::fs::read_to_string(file(name)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| json!({}))
}

fn write(name: &str, v: &Value) {
    if let Err(e) = std::fs::write(file(name), v.to_string()) {
        logf(&format!("{}: {}", name, e));
    }
}

/// New rating after a result (1 win, 0.5 draw, 0 loss); quicker while new.
pub fn rate(own: i32, opponent: i32, result: f64, games: u64) -> i32 {
    let expected = 1.0 / (1.0 + 10f64.powf((opponent - own) as f64 / 400.0));
    let k = if games < 20 { 48.0 } else { 24.0 };
    (own as f64 + k * (result - expected)).round().clamp(100.0, 3200.0) as i32
}

fn square_name(sq: u8) -> String {
    format!("{}{}", (b'a' + sq % 8) as char, sq / 8 + 1)
}

fn random_square() -> u8 {
    (crate::strength::roll() * 64.0) as u8 % 64
}

impl App {
    /// 1 for a win of `me`, 0.5 for a draw, 0 for a loss.
    fn outcome_for(&self, me: Color) -> Option<f64> {
        use crate::game::End;
        Some(match self.game.end()? {
            End::Checkmate(w) | End::Resign(w) | End::Timeout(w) | End::Variant(w) => (w == me) as u8 as f64,
            _ => 0.5,
        })
    }

    /// Called after every screen update; acts only when the game has changed.
    pub fn track_progress(&mut self) {
        let now = (self.game.moves.len(), self.game.end().is_some());
        if now == self.progress.seen || self.drill.is_some() || self.trainer.is_some() || self.net.is_some() || self.tab == 9 {
            return;
        }
        self.progress.seen = now;
        let Mode::Bot(bi, human) = self.mode else { return };
        if now.0 == 0 {
            return;
        }
        let variant = self.game.variant != 0;
        if !now.1 && !variant {
            let save = json!({
                "pgn": self.game.pgn("White", "Black"), "bot": self.bots[bi].name, "botElo": self.bots[bi].elo,
                "black": human == Color::Black, "assisted": self.progress.assisted
            });
            return write("current.json", &save);
        }
        if !now.1 {
            return;
        }
        if !variant {
            let _ = std::fs::remove_file(file("current.json"));
        }
        if self.progress.scored {
            return;
        }
        self.progress.scored = true;
        let Some(result) = self.outcome_for(human) else { return };
        let stars = if result == 1.0 { self.campaign_won() } else { String::new() };
        self.show_over(result, stars.clone());
        if variant || self.progress.assisted || self.game.root_fen != Game::new().root_fen {
            return;
        }
        if self.progress.tournament {
            let name = self.bots[bi].name.clone();
            self.tournament_result(result, &name);
        }
        let mut p = read("profile.json");
        let games = p["games"].as_u64().unwrap_or(0);
        let own = p["elo"].as_i64().unwrap_or(800) as i32;
        let bot = self.bots[bi].elo;
        let new = rate(own, bot, result, games);
        let streak = if result == 1.0 { p["streak"].as_u64().unwrap_or(0) + 1 } else { 0 };
        p["elo"] = new.into();
        let mut hist: Vec<i64> = serde_json::from_value(p["hist"].clone()).unwrap_or_default();
        hist.push(new as i64);
        hist.drain(..hist.len().saturating_sub(30));
        p["hist"] = json!(hist);
        p["games"] = (games + 1).into();
        p["streak"] = streak.into();
        let mut have: Vec<String> = serde_json::from_value(p["ach"].clone()).unwrap_or_default();
        let won = result == 1.0;
        for (key, earned) in [
            ("ach-first", won),
            ("ach-1600", won && bot >= 1600),
            ("ach-2000", won && bot >= 2000),
            ("ach-streak", streak >= 5),
            ("ach-ten", games + 1 >= 10),
        ] {
            if earned && !have.iter().any(|a| a == key) {
                have.push(key.to_string());
            }
        }
        p["ach"] = json!(have);
        write("profile.json", &p);
        let msg = format!("{} {} → {}", self.x("my-elo"), own, new);
        self.show_over(result, format!("{}\n{}", stars, msg));
    }

    /// Rating line, achievements, and the index of the closest opponent.
    pub fn profile_summary(&self) -> (String, usize) {
        let p = read("profile.json");
        let elo = p["elo"].as_i64().unwrap_or(800) as i32;
        let have: Vec<String> = serde_json::from_value(p["ach"].clone()).unwrap_or_default();
        let mut text = format!("{} {} · {}", self.x("my-elo"), elo, self.x(crate::strength::title(elo)));
        if !have.is_empty() {
            let names: Vec<&str> = have.iter().map(|k| self.x(k)).collect();
            text += &format!("\n🏅 {}", names.join(" · "));
        }
        let near = (1..self.bots.len()).min_by_key(|i| (self.bots[*i].elo - elo - 50).abs()).unwrap_or(0);
        (text, near)
    }

    pub fn has_saved_game() -> bool {
        file("current.json").is_file()
    }

    pub fn resume_saved(&mut self) {
        if self.net.is_some() || self.review_busy {
            return;
        }
        let v = read("current.json");
        let Ok(mut g) = Game::from_pgn(v["pgn"].as_str().unwrap_or("")) else { return };
        g.goto(g.moves.len());
        let Some(bi) = self.bots.iter().position(|b| v["bot"] == b.name.as_str()) else { return };
        if bi == 0 {
            self.bots[0].elo = v["botElo"].as_i64().unwrap_or(1500) as i32;
        }
        let human = if v["black"] == true { Color::Black } else { Color::White };
        self.new_game_state(g);
        self.mode = Mode::Bot(bi, human);
        self.flipped = human == Color::Black;
        self.clock = None;
        self.auto_flip = false;
        self.progress.assisted = v["assisted"] == true;
        self.tab = 0;
        self.restart_search();
        self.refresh();
    }

    pub fn coord_start(&mut self) {
        self.progress.coord = match self.progress.coord {
            Some(_) => None,
            None => Some((random_square(), 0, Instant::now())),
        };
        self.refresh();
    }

    /// A board click during the coordinate drill; true if it was consumed.
    pub fn coord_click(&mut self, v: usize) -> bool {
        let Some((target, score, start)) = self.progress.coord else { return false };
        if start.elapsed() > Duration::from_secs(30) {
            self.progress.coord = None;
            let mut p = read("profile.json");
            let best = p["coordBest"].as_u64().unwrap_or(0).max(score as u64);
            p["coordBest"] = best.into();
            write("profile.json", &p);
            let msg = format!("{} {} · {} {}", self.x("coord-score"), score, self.x("coord-best"), best);
            self.toast(&msg);
        } else if self.v2sq(v) == target {
            self.progress.coord = Some((random_square(), score + 1, start));
        } else {
            crate::platform::play("check");
        }
        self.refresh();
        true
    }

    pub fn coord_text(&self) -> String {
        match self.progress.coord {
            Some((t, score, _)) => format!("{}  ·  {}", square_name(t), score),
            None => String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn rating_rises_on_a_win_and_falls_on_a_loss() {
        assert_eq!(super::rate(800, 800, 1.0, 0), 824);
        assert_eq!(super::rate(800, 800, 0.0, 30), 788);
        assert_eq!(super::rate(110, 100, 0.0, 0), 100);
    }
}
