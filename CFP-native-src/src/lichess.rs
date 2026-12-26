//! Lichess: recent games for review, and casual play through the official Board API.
//! The engine stays off while a Lichess game is running (fair-play rule).

use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::Value;
use shakmaty::Color;
use slint::{ModelRc, SharedString, VecModel};

use crate::app::App;
use crate::game::Game;
use crate::{logf, platform, with_app};

const HOST: &str = "https://lichess.org";
/// True from the request for a game until Lichess reports that it ended.
pub static LIVE: AtomicBool = AtomicBool::new(false);

fn later(f: impl FnOnce(&mut App) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        with_app(|a| f(a));
    });
}

fn get(token: &str, path: &str) -> ureq::Request {
    let r = ureq::get(&format!("{}{}", HOST, path));
    if token.is_empty() { r } else { r.set("Authorization", &format!("Bearer {}", token)) }
}

fn post(token: &str, path: &str) -> ureq::Request {
    ureq::post(&format!("{}{}", HOST, path)).set("Authorization", &format!("Bearer {}", token))
}

fn playing(token: &str) -> Option<(String, Color)> {
    let v: Value = get(token, "/api/account/playing").timeout(Duration::from_secs(10)).call().ok()?.into_json().ok()?;
    let g = v["nowPlaying"].get(0)?;
    let color = if g["color"] == "black" { Color::Black } else { Color::White };
    Some((g["gameId"].as_str()?.to_string(), color))
}

pub fn send(token: String, id: String, line: String) {
    std::thread::spawn(move || {
        let path = match line.strip_prefix("move ") {
            Some(uci) => format!("/api/board/game/{}/move/{}", id, uci),
            None if line == "draw" => format!("/api/board/game/{}/draw/yes", id),
            None => format!("/api/board/game/{}/resign", id),
        };
        if let Err(e) = post(&token, &path).timeout(Duration::from_secs(15)).call() {
            logf(&format!("lichess send: {}", e));
            // before both sides have moved a game is aborted, not resigned
            if line == "resign" && post(&token, &format!("/api/board/game/{}/abort", id)).timeout(Duration::from_secs(15)).call().is_ok() {
                return;
            }
            // leave the board so that "resume" reloads the true position
            later(|a| a.net_finish("li-send-fail"));
        }
    });
}

/// Follow one game until it ends, reconnecting if the stream drops.
fn follow(token: String, id: String, gen: u64) {
    loop {
        match get(&token, &format!("/api/board/game/stream/{}", id)).call() {
            Ok(res) => {
                for line in BufReader::new(res.into_reader()).lines() {
                    let Ok(line) = line else { break };
                    let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                    let state = match v["type"].as_str() {
                        Some("gameFull") => v["state"].clone(),
                        Some("gameState") => v,
                        _ => continue,
                    };
                    let over = !matches!(state["status"].as_str(), Some("started") | Some("created"));
                    if over {
                        LIVE.store(false, Ordering::SeqCst);
                    }
                    later(move |a| a.li_state(gen, &state));
                    if over {
                        return;
                    }
                }
            }
            Err(ureq::Error::Status(code, _)) if code < 500 && code != 429 => {
                LIVE.store(false, Ordering::SeqCst);
                return later(|a| a.li_say("li-fail"));
            }
            Err(e) => logf(&format!("lichess stream: {}", e)),
        }
        std::thread::sleep(Duration::from_secs(5));
    }
}

impl App {
    pub fn li_say(&mut self, key: &str) {
        let msg = self.x(key);
        self.toast(msg);
    }

    /// kind: 0 resume, 1 play the Lichess computer, 2 find a 10+0 opponent.
    pub fn li_play(&mut self, token: String, kind: i32) {
        let token = token.trim().to_string();
        if token.is_empty() {
            return self.li_say("li-need-token");
        }
        // resuming stays possible after leaving a running game
        if self.review_busy || self.net.is_some() || (LIVE.swap(true, Ordering::SeqCst) && kind != 0) {
            return;
        }
        self.restart_search(); // stops the engine
        self.li_say("li-connecting");
        std::thread::spawn(move || {
            let started = match kind {
                1 => post(&token, "/api/challenge/ai")
                    .timeout(Duration::from_secs(15))
                    .send_form(&[("level", "3"), ("clock.limit", "600"), ("clock.increment", "0")])
                    .map(|_| ())
                    .map_err(|e| logf(&format!("lichess ai: {}", e)))
                    .is_ok(),
                2 => {
                    let t = token.clone();
                    // the seek lives as long as this request stays open
                    std::thread::spawn(move || {
                        let r = post(&t, "/api/board/seek").timeout(Duration::from_secs(110)).send_form(&[("rated", "false"), ("time", "10"), ("increment", "0")]);
                        match r {
                            Ok(res) => {
                                let _ = res.into_string();
                            }
                            Err(e) => logf(&format!("lichess seek: {}", e)),
                        }
                    });
                    true
                }
                _ => true,
            };
            let tries = if kind == 2 { 60 } else { 4 };
            let found = if started {
                (0..tries).find_map(|_| {
                    std::thread::sleep(Duration::from_secs(2));
                    playing(&token)
                })
            } else {
                None
            };
            match found {
                Some((id, color)) => later(move |a| a.li_start(token, id, color)),
                None => {
                    LIVE.store(false, Ordering::SeqCst);
                    later(|a| {
                        a.li_say("li-fail");
                        a.restart_search();
                    });
                }
            }
        });
    }

    fn li_start(&mut self, token: String, id: String, color: Color) {
        self.new_game_state(Game::new());
        let gen = self.net_gen;
        self.li_attach(token.clone(), id.clone(), color);
        std::thread::spawn(move || follow(token, id, gen));
    }

    fn li_state(&mut self, gen: u64, state: &Value) {
        let status = state["status"].as_str().unwrap_or("");
        if gen != self.net_gen {
            return;
        }
        let Some(color) = self.net_color() else { return };
        self.game.goto(self.game.moves.len());
        let moves: Vec<&str> = state["moves"].as_str().unwrap_or("").split_whitespace().collect();
        while self.game.moves.len() < moves.len() {
            let mine = self.game.turn() == color;
            let Ok(rec) = self.game.play_uci(moves[self.game.moves.len()]) else { break };
            // our own moves arrive here only when made elsewhere
            if !mine {
                self.after_move(&rec);
            }
        }
        if !matches!(status, "started" | "created") {
            if self.game.end().is_none() {
                match state["winner"].as_str() {
                    Some("white") => self.game.resign(Color::Black),
                    Some("black") => self.game.resign(Color::White),
                    _ => {}
                }
                platform::play("game-end");
            }
            self.net_finish("li-over");
        } else {
            let ms = |k: &str| state[k].as_u64().unwrap_or(0);
            self.li_clock = Some((ms("wtime"), ms("btime"), std::time::Instant::now()));
            self.li_tick();
            if state[if color == Color::White { "bdraw" } else { "wdraw" }] == true {
                self.li_say("li-draw-offered");
            }
        }
        self.refresh();
    }

    /// The last games of a player, as PGN, for review.
    pub fn li_games(&mut self, user: String) {
        let user = user.trim().to_string();
        if user.is_empty() || !user.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            return self.li_say("li-fail");
        }
        self.li_say("li-connecting");
        std::thread::spawn(move || {
            let res = get("", &format!("/api/games/user/{}?max=10&pgnInJson=true", user))
                .set("Accept", "application/x-ndjson")
                .timeout(Duration::from_secs(30))
                .call()
                .ok()
                .and_then(|r| r.into_string().ok());
            later(move |a| {
                let Some(text) = res else { return a.li_say("li-fail") };
                a.li_list = text
                    .lines()
                    .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                    .filter(|v| v["variant"] == "standard")
                    .filter_map(|v| {
                        let name = |c: &str| v["players"][c]["user"]["name"].as_str().unwrap_or("Stockfish").to_string();
                        let score = match v["winner"].as_str() {
                            Some("white") => "1-0",
                            Some("black") => "0-1",
                            _ => "½-½",
                        };
                        Some((format!("{}  {}  {}", name("white"), score, name("black")), v["pgn"].as_str()?.to_string()))
                    })
                    .collect();
                if a.li_list.is_empty() {
                    a.li_say("li-none");
                }
                a.refresh();
            });
        });
    }

    pub fn li_open(&mut self, i: usize) {
        let Some(pgn) = self.li_list.get(i).map(|g| g.1.clone()) else { return };
        if self.review_busy || self.net.is_some() || LIVE.load(Ordering::SeqCst) {
            return;
        }
        let Ok(g) = Game::from_pgn(&pgn) else { return self.li_say("li-fail") };
        self.new_game_state(g);
        self.game.goto(self.game.moves.len());
        self.tab = 2;
        self.restart_search();
        self.start_review(0);
        self.refresh();
    }

    pub fn li_model(&self) -> ModelRc<SharedString> {
        ModelRc::new(VecModel::from(self.li_list.iter().map(|g| SharedString::from(g.0.as_str())).collect::<Vec<_>>()))
    }
}
