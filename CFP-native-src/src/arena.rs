//! Variants, bot campaign, puzzle rush and the game-over screen.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use shakmaty::{Color, Position};

use crate::app::{App, Mode};
use crate::game::Game;
use crate::{user_dir, with_app};

const RUSH_SECONDS: u64 = 180;

pub struct Rush {
    start: Instant,
    pub solved: u32,
    pub wrong: u32,
    /// every puzzle shown, in order
    pub played: Vec<Played>,
    /// an answer is in and the next puzzle is on its way
    pub wait: bool,
}

#[derive(Clone)]
pub struct Played {
    pub fen: String,
    rating: i64,
    /// 1 solved, 0 failed, 2 not finished
    result: u8,
}

/// The puzzles of the last finished rush.
fn last_rush() -> Vec<Played> {
    let p = profile();
    p["rushLast"]
        .as_array()
        .map(|a| a.iter().filter_map(|v| Some(Played { fen: v["fen"].as_str()?.to_string(), rating: v["rating"].as_i64().unwrap_or(0), result: v["result"].as_u64().unwrap_or(2) as u8 })).collect())
        .unwrap_or_default()
}

fn profile() -> Value {
    std::fs::read_to_string(format!("{}/profile.json", user_dir())).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| json!({}))
}

fn save(p: &Value) {
    let _ = std::fs::write(format!("{}/profile.json", user_dir()), p.to_string());
}

impl App {
    fn occupied(&self) -> bool {
        self.net.is_some() || self.review_busy || crate::lichess::LIVE.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Start a game against `bot` (no clock).
    pub fn start_match(&mut self, bot: usize, human: Color, variant: u8) {
        if self.occupied() || bot >= self.bots.len() {
            return;
        }
        let g = if variant == 3 {
            let Ok(g) = Game::new_960((crate::strength::roll() * 960.0) as u32) else { return };
            g
        } else {
            let mut g = Game::new();
            g.variant = variant;
            g
        };
        self.new_game_state(g);
        self.mode = Mode::Bot(bot, human);
        self.flipped = human == Color::Black;
        self.clock = None;
        self.auto_flip = false;
        self.tab = 0;
        self.restart_search();
        self.refresh();
    }

    pub fn variant_start(&mut self, variant: u8) {
        let bot = self.profile_summary().1;
        if variant == 3 {
            // without it nobody can play the other side properly
            if !crate::fairy::available() {
                return self.li_say("fairy-missing");
            }
            self.start_match(bot, Color::White, variant);
            return self.li_say("v-960-rule");
        }
        self.start_match(bot, Color::White, variant);
        let rule = self.x(if variant == 1 { "v-three-rule" } else { "v-hill-rule" });
        let msg = if crate::fairy::available() { rule.to_string() } else { format!("{} · {}", rule, self.x("fairy-missing")) };
        self.toast(&msg);
    }

    /// Bots from the weakest to the strongest; the Engine entry is not part of it.
    fn ladder(&self) -> Vec<usize> {
        let mut v: Vec<usize> = (1..self.bots.len()).filter(|i| self.bots[*i].style != "maia").collect();
        v.sort_by_key(|i| self.bots[*i].elo);
        v
    }

    pub fn campaign_play(&mut self) {
        let ladder = self.ladder();
        let stage = profile()["camp"].as_u64().unwrap_or(0) as usize;
        let Some(&bot) = ladder.get(stage.min(ladder.len().saturating_sub(1))) else { return };
        self.start_match(bot, Color::White, 0);
        self.progress.campaign = true;
    }

    pub fn campaign_text(&self) -> String {
        let p = profile();
        let n = self.ladder().len() as u64;
        format!("{}  {}/{}  ★ {}", self.x("campaign"), (p["camp"].as_u64().unwrap_or(0) + 1).min(n), n, p["stars"].as_u64().unwrap_or(0))
    }

    /// Three stars for a clean win, one if a hint or takeback was used.
    pub fn campaign_won(&mut self) -> String {
        if !self.progress.campaign {
            return String::new();
        }
        self.progress.campaign = false;
        let stars = if self.progress.assisted { 1 } else { 3 };
        let mut p = profile();
        p["camp"] = (p["camp"].as_u64().unwrap_or(0) + 1).into();
        p["stars"] = (p["stars"].as_u64().unwrap_or(0) + stars).into();
        save(&p);
        "★".repeat(stars as usize)
    }

    /// The overlay shown when a game against a bot ends.
    pub fn show_over(&mut self, result: f64, detail: String) {
        let key = if result == 1.0 { "over-win" } else if result == 0.0 { "over-loss" } else { "over-draw" };
        self.over = Some((self.x(key).to_string(), detail));
    }

    pub fn over_action(&mut self, action: i32) {
        self.over = None;
        match action {
            0 => {
                if let Mode::Bot(bot, human) = self.mode {
                    let variant = self.game.variant;
                    let campaign = self.progress.campaign;
                    let blind = self.blind;
                    let time = self.clock.as_ref().map(|c| c.fresh());
                    self.start_match(bot, human.other(), variant);
                    self.progress.campaign = campaign;
                    self.blind = blind;
                    self.clock = time;
                }
            }
            1 if self.game.variant == 0 => {
                self.tab = 2;
                self.start_review(0);
            }
            _ => {}
        }
        self.refresh();
    }

    pub fn rush_toggle(&mut self) {
        if self.rush.is_some() {
            self.rush_end();
        } else if !self.occupied() && !self.busy_elsewhere() {
            self.rush = Some(Rush { start: Instant::now(), solved: 0, wrong: 0, played: vec![], wait: false });
            self.rush_next();
        }
        self.refresh();
    }

    pub fn rush_played(&mut self, p: &Value) {
        if let Some(r) = self.rush.as_mut() {
            r.wait = false;
            r.played.push(Played { fen: p["fen"].as_str().unwrap_or("").to_string(), rating: p["rating"].as_i64().unwrap_or(0), result: 2 });
        }
    }

    /// Record the running rush; true if there was one.
    pub fn save_rush(&mut self) -> bool {
        let Some(r) = self.rush.take() else { return false };
        let mut p = profile();
        let best = p["rushBest"].as_u64().unwrap_or(0).max(r.solved as u64);
        p["rushBest"] = best.into();
        p["rushLast"] = r.played.iter().map(|x| json!({"fen": x.fen, "rating": x.rating, "result": x.result})).collect::<Vec<_>>().into();
        save(&p);
        true
    }

    pub fn rush_end(&mut self) {
        if !self.save_rush() {
            return;
        }
        // close the current puzzle and show what was played
        self.trainer = None;
        self.progress.puzzle = None;
        self.rush_review = true;
        self.restart_search();
        self.refresh();
    }

    pub fn rush_show(&mut self, on: bool) {
        self.rush_review = on && self.rush.is_none();
        self.refresh();
    }

    /// Practise puzzle `i` of the last rush again (no rating change).
    pub fn rush_retry(&mut self, i: usize) {
        if self.rush.is_some() {
            return;
        }
        let Some(x) = last_rush().into_iter().nth(i) else { return };
        let found = crate::play::PUZZLES.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find(|p| p["fen"] == x.fen.as_str());
        if let Some(p) = found {
            self.load_puzzle(&p, false);
        }
    }

    /// Records the answer to the current puzzle and locks the board.
    fn rush_answer(&mut self, ok: bool) -> bool {
        let Some(r) = self.rush.as_mut() else { return false };
        if let Some(x) = r.played.last_mut() {
            x.result = ok as u8;
        }
        if ok {
            r.solved += 1;
        } else {
            r.wrong += 1;
        }
        r.wait = true;
        true
    }

    fn rush_after(&self, ms: u64) {
        let id = self.game_id;
        slint::Timer::single_shot(Duration::from_millis(ms), move || {
            with_app(|a| {
                // nothing else was opened in the meantime
                if a.game_id != id {
                    return;
                }
                if a.rush.as_ref().is_some_and(|r| r.wrong >= 3) {
                    a.rush_end();
                } else {
                    a.rush_next();
                }
            });
        });
    }

    pub fn rush_solved(&mut self) {
        if self.rush_answer(true) {
            self.rush_after(600);
        }
    }

    pub fn rush_miss(&mut self) {
        if self.rush_answer(false) {
            self.puzzle_failed();
            let msg = self.x("rush-wrong");
            self.toast(msg);
            self.rush_after(900);
        }
    }

    pub fn blind_toggle(&mut self) {
        if self.blind {
            self.blind = false;
        } else if matches!(self.mode, Mode::Bot(..)) && self.game.end().is_none() && self.trainer.is_none() && self.drill.is_none() {
            self.blind = true;
        } else if !self.occupied() {
            // not in a game: start one against the bot closest to the player
            let bot = self.profile_summary().1;
            self.start_match(bot, Color::White, 0);
            self.blind = matches!(self.mode, Mode::Bot(..));
        }
        self.refresh();
    }

    /// Pieces are hidden only while a bot game is being played.
    fn blind_now(&self) -> bool {
        self.blind && matches!(self.mode, Mode::Bot(..)) && self.tab != 2 && self.tab != 9 && self.game.end().is_none() && self.trainer.is_none() && self.drill.is_none()
    }

    fn rush_label(&self) -> String {
        match &self.rush {
            Some(r) => {
                let left = RUSH_SECONDS.saturating_sub(r.start.elapsed().as_secs());
                format!("⏱ {}:{:02}  ✓ {}  ✗ {}/3", left / 60, left % 60, r.solved, r.wrong)
            }
            None => self.x("rush").to_string(),
        }
    }

    /// Called by the clock ticker.
    pub fn rush_tick(&mut self) {
        let Some(r) = self.rush.as_ref() else { return };
        if r.start.elapsed().as_secs() >= RUSH_SECONDS {
            return self.rush_end();
        }
        if let Some(ui) = self.ui() {
            ui.set_rush_label(self.rush_label().into());
        }
    }

    pub fn arena_labels(&self) {
        let Some(ui) = self.ui() else { return };
        ui.set_rush_label(self.rush_label().into());
        ui.set_campaign_label(self.campaign_text().into());
        ui.set_three_label(self.x("v-three").into());
        ui.set_hill_label(self.x("v-hill").into());
        ui.set_blind(self.blind_now());
        let played = if self.rush_review || self.tab == 11 { last_rush() } else { vec![] };
        let rows: Vec<slint::SharedString> = played
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let mark = ["✗", "✓", "…"][p.result.min(2) as usize];
                format!("{}   {} {}   ({})", mark, self.x("puzzle"), i + 1, p.rating).into()
            })
            .collect();
        ui.set_rush_last_label(if rows.is_empty() || self.rush.is_some() { "".into() } else { self.x("rush-last").into() });
        ui.set_rush_title(if self.rush_review {
            format!("{} {}/{}", self.x("coord-score"), played.iter().filter(|p| p.result == 1).count(), played.len()).into()
        } else {
            "".into()
        });
        ui.set_rush_hint(self.x("rush-retry").into());
        ui.set_rush_rows(slint::ModelRc::new(slint::VecModel::from(rows)));
        ui.set_blind_label(self.x("blind").into());
        let (title, detail) = self.over.clone().unwrap_or_default();
        ui.set_over_title(title.into());
        ui.set_over_detail(detail.into());
        ui.set_t_rematch(self.x("rematch").into());
        ui.set_t_review(if self.game.variant == 0 { self.x("to-review").into() } else { "".into() });
        ui.set_t_close(self.x("close").into());
        let checks = if self.game.variant == 1 { format!("♔ {}/3   ♚ {}/3", self.game.checks(Color::White), self.game.checks(Color::Black)) } else { String::new() };
        ui.set_variant_text(checks.into());
        ui.set_vision_label(self.x("vision").into());
        ui.set_guess_label(self.x("guess").into());
        ui.set_history_text(if self.tab == 11 { self.history_text().into() } else { "".into() });
    }
}

/// Squares of opponent pieces the side to move can win.
fn winnable(g: &Game) -> Vec<u8> {
    let p = g.current();
    p.board().occupied().into_iter().filter(|s| crate::review::see(p, *s) > 0).map(|s| u32::from(s) as u8).collect()
}

impl App {
    /// Vision drill: click every piece that can be won.
    pub fn vision_next(&mut self) {
        if self.occupied() {
            return;
        }
        let all: Vec<&str> = crate::play::PUZZLES.lines().collect();
        let start = (crate::strength::roll() * all.len() as f64) as usize;
        for k in 0..all.len() {
            let Ok(p) = serde_json::from_str::<Value>(all[(start + k) % all.len()]) else { continue };
            let Ok(g) = Game::from_fen(p["fen"].as_str().unwrap_or("")) else { continue };
            let targets = winnable(&g);
            if targets.is_empty() {
                continue;
            }
            let score = self.vision.as_ref().map(|v| v.1).unwrap_or(0);
            let black = g.turn() == Color::Black;
            self.new_game_state(g);
            self.mode = Mode::Free;
            self.clock = None;
            self.flipped = black;
            self.tab = 11;
            self.vision = Some((targets, score));
            self.restart_search();
            self.li_say("vision-rule");
            self.refresh();
            return;
        }
    }

    /// A board click during the vision drill; true if it was consumed.
    pub fn vision_click(&mut self, v: usize) -> bool {
        if self.vision.is_none() || self.tab != 11 {
            return false;
        }
        let sq = self.v2sq(v);
        let Some((targets, score)) = self.vision.as_mut() else { return false };
        if let Some(i) = targets.iter().position(|t| *t == sq) {
            targets.remove(i);
            *score += 1;
            let done = targets.is_empty();
            self.marks.push((sq, sq));
            if done {
                self.vision_next();
            }
        } else {
            crate::platform::play("illegal");
        }
        self.refresh();
        true
    }

    /// Guess the moves of the loaded game, playing the side at the bottom.
    pub fn guess_start(&mut self) {
        let user = if self.flipped { Color::Black } else { Color::White };
        self.start_train(user, false);
        if self.trainer.is_some() {
            self.guess = Some((0, 0, false));
        }
        self.refresh();
    }

    pub fn guess_step(&mut self, right: bool) {
        let Some(g) = self.guess.as_mut() else { return };
        if right {
            g.1 += 1;
            g.0 += !g.2 as u32;
        }
        g.2 = !right;
    }

    pub fn guess_finish(&mut self) {
        if let Some((first, total, _)) = self.guess.take() {
            if total > 0 {
                let msg = format!("{} {}/{} ({}%)", self.x("coord-score"), first, total, first * 100 / total);
                self.toast(&msg);
            }
        }
    }

    /// The last ratings as a small chart.
    pub fn history_text(&self) -> String {
        let p = profile();
        let h: Vec<i64> = p["hist"].as_array().map(|a| a.iter().filter_map(Value::as_i64).collect()).unwrap_or_default();
        if h.is_empty() {
            return String::new();
        }
        let top = h.iter().copied().max().unwrap_or(1).max(1);
        let bars: Vec<String> = h.iter().rev().take(10).rev().map(|e| format!("{} {}", "▮".repeat((e * 18 / top) as usize), e)).collect();
        format!("{} ({} {})\n{}", self.x("my-elo"), p["games"].as_u64().unwrap_or(0), self.x("games"), bars.join("\n"))
    }
}
