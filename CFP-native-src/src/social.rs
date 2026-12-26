//! Opening repertoire with spaced repetition, the player's name, and the
//! extras of a two-computer game: chat, draw offer, rematch.

use serde_json::{json, Value};
use shakmaty::Color;

use crate::app::{App, Mode};
use crate::game::{End, Game};
use crate::{logf, user_dir};

#[derive(Default)]
pub struct Social {
    /// repertoire line under review: index, missed
    pub review: Option<(usize, bool)>,
    pub chat: Vec<String>,
    draw_mine: bool,
    draw_theirs: bool,
    rematch_mine: bool,
    rematch_theirs: bool,
}

fn day() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 86400).unwrap_or(0)
}

fn lines() -> Vec<Value> {
    std::fs::read_to_string(format!("{}/repertoire.json", user_dir())).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn store(v: &[Value]) {
    if let Err(e) = std::fs::write(format!("{}/repertoire.json", user_dir()), Value::from(v.to_vec()).to_string()) {
        logf(&format!("repertoire: {}", e));
    }
}

/// Days until a line comes back: doubled after a clean review, one after a miss.
fn next_gap(gap: u64, missed: bool) -> u64 {
    if missed { 1 } else { (gap * 2).clamp(1, 60) }
}

impl App {
    /// Save the moves on the board as a line to learn, for the side at the bottom.
    pub fn rep_add(&mut self) {
        if self.game.moves.is_empty() || self.game.variant != 0 || self.game.root_fen != Game::new().root_fen {
            return self.li_say("rep-none");
        }
        let line: Vec<&str> = self.game.moves.iter().map(|m| m.uci.as_str()).collect();
        let mut all = lines();
        let black = self.flipped;
        if !all.iter().any(|l| l["black"] == black && l["line"] == json!(line)) {
            all.push(json!({"line": line, "black": black, "gap": 0, "due": day()}));
            store(&all);
        }
        self.li_say("rep-saved");
        self.refresh();
    }

    pub fn rep_review(&mut self) {
        if self.net.is_some() || self.review_busy {
            return;
        }
        let all = lines();
        let Some(i) = all.iter().position(|l| l["due"].as_u64().unwrap_or(0) <= day()) else { return self.li_say("rep-done") };
        let mut g = Game::new();
        for m in all[i]["line"].as_array().into_iter().flatten() {
            if g.play_uci(m.as_str().unwrap_or("")).is_err() {
                return;
            }
        }
        let user = if all[i]["black"] == true { Color::Black } else { Color::White };
        self.new_game_state(g);
        self.mode = Mode::Free;
        self.clock = None;
        self.tab = 11;
        self.social.review = Some((i, false));
        self.start_train(user, false);
        self.refresh();
    }

    pub fn rep_step(&mut self, right: bool) {
        if let Some(r) = self.social.review.as_mut() {
            r.1 |= !right;
        }
    }

    pub fn rep_finish(&mut self) {
        let Some((i, missed)) = self.social.review.take() else { return };
        let mut all = lines();
        let Some(l) = all.get_mut(i) else { return };
        let gap = next_gap(l["gap"].as_u64().unwrap_or(0), missed);
        l["gap"] = gap.into();
        l["due"] = (day() + gap).into();
        store(&all);
    }

    pub fn rep_label(&self) -> String {
        let all = lines();
        let due = all.iter().filter(|l| l["due"].as_u64().unwrap_or(0) <= day()).count();
        format!("{}  {}/{}", self.x("rep-review"), due, all.len())
    }

    pub fn set_player(&mut self, name: String) {
        self.st.ui.name = name.chars().filter(|c| !c.is_control()).take(20).collect();
        self.save_settings();
        self.refresh();
    }

    fn lan(&self) -> bool {
        self.net.is_some() && !crate::lichess::LIVE.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn note(&mut self, line: String) {
        self.social.chat.push(line);
        let extra = self.social.chat.len().saturating_sub(5);
        self.social.chat.drain(..extra);
        self.refresh();
    }

    pub fn chat_send(&mut self, text: String) {
        let text: String = text.chars().filter(|c| !c.is_control()).take(120).collect();
        if self.lan() && !text.trim().is_empty() {
            self.net_send(&format!("chat {}", text));
            self.note(format!("▸ {}", text));
        }
    }

    /// 0 offers or accepts a draw, 1 asks for or accepts a rematch.
    pub fn lan_action(&mut self, action: i32) {
        if !self.lan() {
            return;
        }
        if action == 0 && self.game.end().is_none() {
            self.social.draw_mine = true;
            self.net_send("draw");
        } else if action == 1 && self.game.end().is_some() {
            self.social.rematch_mine = true;
            self.net_send("rematch");
        }
        self.settle();
    }

    /// A line from the other computer; true if it was one of ours.
    pub fn lan_receive(&mut self, line: &str) -> bool {
        if let Some(times) = line.strip_prefix("clock ") {
            let v: Vec<i64> = times.split(' ').filter_map(|x| x.parse().ok()).collect();
            if let (Some(c), [w, b]) = (self.clock.as_mut(), v.as_slice()) {
                c.w = (*w).clamp(0, 600_000);
                c.b = (*b).clamp(0, 600_000);
            }
        } else if line == "flag" {
            if let (Some(mine), true) = (self.net_color(), self.game.end().is_none()) {
                self.flag_fall(mine != Color::White);
            }
        } else if let Some(text) = line.strip_prefix("chat ") {
            let text: String = text.chars().filter(|c| !c.is_control()).take(120).collect();
            self.note(format!("◂ {}", text));
        } else if line == "draw" {
            self.social.draw_theirs = true;
            self.li_say("draw-offered");
            self.settle();
        } else if line == "rematch" {
            self.social.rematch_theirs = true;
            self.li_say("rematch-offered");
            self.settle();
        } else {
            return false;
        }
        true
    }

    fn settle(&mut self) {
        if self.social.draw_mine && self.social.draw_theirs && self.game.end().is_none() {
            self.game.claimed = Some(End::Agreed);
            crate::platform::play("game-end");
        }
        if self.social.rematch_mine && self.social.rematch_theirs {
            // a new game on the same connection, colours swapped
            let (Some(mut net), gen, status) = (self.net.take(), self.net_gen, self.net_status.clone()) else { return };
            let chat = std::mem::take(&mut self.social.chat);
            self.new_game_state(Game::new());
            net.color = net.color.other();
            self.flipped = net.color == Color::Black;
            self.net = Some(net);
            self.clock = Some(crate::clock::Clock::new(600, 0));
            self.net_gen = gen;
            self.net_status = status;
            self.social.chat = chat;
        }
        self.refresh();
    }

    /// A move ends a pending draw offer.
    pub fn draw_lapses(&mut self) {
        self.social.draw_mine = false;
        self.social.draw_theirs = false;
    }

    pub fn social_labels(&self) {
        let Some(ui) = self.ui() else { return };
        ui.set_lan(self.lan());
        ui.set_chat_log(self.social.chat.join("\n").into());
        ui.set_lan_draw(self.x("li-draw").into());
        ui.set_lan_rematch(self.x("rematch").into());
        ui.set_game_over(self.game.end().is_some());
        ui.set_rep_add_label(self.x("rep-add").into());
        ui.set_rep_label(if self.tab == 11 { self.rep_label().into() } else { "".into() });
        ui.set_player_name(self.st.ui.name.as_str().into());
        ui.set_t_name(self.x("your-name").into());
        if let Mode::Bot(_, human) = self.mode {
            if !self.st.ui.name.is_empty() {
                // the bar at the bottom belongs to whoever the board faces
                let bottom = if self.flipped { Color::Black } else { Color::White };
                if human == bottom {
                    ui.set_bottom_title(self.st.ui.name.as_str().into());
                } else {
                    ui.set_top_title(self.st.ui.name.as_str().into());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn lines_return_later_after_clean_reviews() {
        assert_eq!(super::next_gap(0, false), 1);
        assert_eq!(super::next_gap(4, false), 8);
        assert_eq!(super::next_gap(32, false), 60);
        assert_eq!(super::next_gap(32, true), 1);
    }
}
