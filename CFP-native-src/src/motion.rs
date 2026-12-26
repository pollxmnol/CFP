// Sounds when stepping through a game, piece animations, clocks, engine download.

use std::time::{Duration, Instant};

use shakmaty::Color;

use crate::anims::{ActiveAnim, Item};
use crate::app::*;
use crate::{anims, clock, dl, engine, logf, platform, MainWindow};

impl App {
    // ------------------------------------------------------------ sounds
    pub fn move_sound(&self, idx: usize, forward: bool) -> &'static str {
        let rec = match self.game.moves.get(idx) {
            Some(r) => r,
            None => return "move",
        };
        if forward && idx + 1 == self.game.moves.len() && self.game.end().is_some() {
            "game-end"
        } else if rec.check {
            "check"
        } else if rec.promo.is_some() {
            "promote"
        } else if rec.capture {
            "capture"
        } else if rec.castle {
            "castle"
        } else {
            "move"
        }
    }

    /// Sound (and animation) when the displayed position changes by navigation.
    pub fn nav_feedback(&mut self, old: usize, new: usize) {
        let (idx, fwd) = if new > old { (new - 1, true) } else { (old - 1, false) };
        platform::play(self.move_sound(idx, fwd));
        if new.abs_diff(old) == 1 {
            if let Some(rec) = self.game.moves.get(idx).cloned() {
                self.start_move_anim(rec.from, rec.to, rec.castle, fwd);
            }
        }
    }

    // --------------------------------------------------------- animations
    pub fn cur_anim(&self) -> anims::Anim {
        self.anims.iter().find(|a| a.id == self.st.anim).or_else(|| self.anims.first()).cloned().unwrap_or_else(|| anims::list("")[0].clone())
    }

    /// Slides the piece of a move (forward) or back (reverse). Call after the board shows the new position.
    pub fn start_move_anim(&mut self, from: u8, to: u8, castle: bool, forward: bool) {
        if castle && self.game.variant == 3 {
            return;
        }
        let def = self.cur_anim();
        if def.duration_ms == 0 || self.tab == 9 || self.anims.is_empty() {
            return;
        }
        let board = self.game.board();
        let cell = |sq: u8| -> (f32, f32) {
            let v = self.sq2v(sq);
            ((v % 8) as f32, (v / 8) as f32)
        };
        let (src, dst) = if forward { (from, to) } else { (to, from) };
        let shown = if forward { to } else { from }; // the square where the piece stands now
        let piece = board[shown as usize] as i32;
        if piece < 0 {
            return;
        }
        let knight = piece % 6 == 1;
        let mut items = vec![Item { piece, from: cell(src), to: cell(dst), knight }];
        let mut hide = vec![shown];
        if castle {
            let rank = from / 8;
            let (rf, rt) = if to % 8 == 6 { (7u8, 5u8) } else { (0u8, 3u8) };
            let (rf, rt) = (rank * 8 + rf, rank * 8 + rt);
            let (rsrc, rdst) = if forward { (rf, rt) } else { (rt, rf) };
            let rshown = if forward { rt } else { rf };
            let rp = board[rshown as usize] as i32;
            if rp >= 0 {
                items.push(Item { piece: rp, from: cell(rsrc), to: cell(rdst), knight: false });
                hide.push(rshown);
            }
        }
        let mut def = def;
        def.duration_ms = def.duration_ms.max(240);
        if items.len() == 2 {
            def.duration_ms = (def.duration_ms * 2).clamp(480, 700);
        }
        match self.st.ui.anim_speed {
            1 => def.duration_ms = def.duration_ms * 9 / 5,
            2 => def.duration_ms = def.duration_ms * 11 / 20,
            3 => def.duration_ms = 1,
            _ => {}
        }
        self.anim_active = Some(ActiveAnim { start: Instant::now(), def, items, hide });
        self.anim_timer.start(slint::TimerMode::Repeated, Duration::from_millis(8), || {
            with_app(|a| a.anim_tick());
        });
        self.anim_tick();
    }

    pub fn anim_tick(&mut self) {
        let ui = match self.ui() {
            Some(u) => u,
            None => return,
        };
        let done = match &self.anim_active {
            None => true,
            Some(a) => a.start.elapsed().as_millis() as u64 >= a.def.duration_ms,
        };
        if done {
            self.anim_timer.stop();
            self.anim_active = None;
            ui.set_anim1_on(false);
            ui.set_anim2_on(false);
            self.refresh();
            return;
        }
        let a = self.anim_active.as_ref().unwrap();
        let t = a.start.elapsed().as_secs_f32() / (a.def.duration_ms as f32 / 1000.0);
        let castle = a.items.len() == 2;
        for (i, it) in a.items.iter().enumerate() {
            // castling: the king glides first, then the rook leaps over it
            let tt = match (castle, i) {
                (true, 0) => (t / 0.75).clamp(0.0, 1.0),
                (true, _) => ((t - 0.25) / 0.75).clamp(0.0, 1.0),
                _ => t.clamp(0.0, 1.0),
            };
            // smootherstep: no jerk at either end
            let p = if castle { tt * tt * tt * (tt * (tt * 6.0 - 15.0) + 10.0) } else { anims::ease(&a.def.easing, tt) };
            let bump = (std::f32::consts::PI * tt).sin();
            let arc = if castle && i == 1 { 0.85 } else if it.knight { a.def.arc_knights } else { a.def.arc };
            let lift = arc * bump;
            let x = it.from.0 + (it.to.0 - it.from.0) * p;
            let y = it.from.1 + (it.to.1 - it.from.1) * p - lift;
            let sc = 1.0 + (a.def.scale - 1.0) * bump;
            let rot = a.def.rotate * bump;
            if i == 0 {
                ui.set_anim1_piece(it.piece);
                ui.set_anim1_x(x);
                ui.set_anim1_y(y);
                ui.set_anim1_scale(sc);
                ui.set_anim1_rot(rot);
                ui.set_anim1_on(true);
            } else {
                ui.set_anim2_piece(it.piece);
                ui.set_anim2_x(x);
                ui.set_anim2_y(y);
                ui.set_anim2_scale(sc);
                ui.set_anim2_rot(rot);
                ui.set_anim2_on(true);
            }
        }
        if a.items.len() < 2 {
            ui.set_anim2_on(false);
        }
    }

    // ------------------------------------------------------------- clocks
    /// A move was played: charge the mover's time, add the increment, start the clock.
    pub fn clock_after_move(&mut self) {
        let mover_white = self.game.turn() == Color::Black;
        if let Some(c) = &mut self.clock {
            let now = Instant::now();
            if c.started {
                if let Some(l) = c.last {
                    c.sub(mover_white, now.duration_since(l).as_millis() as i64);
                }
            }
            let inc = c.inc;
            c.add(mover_white, inc);
            c.started = true;
            c.last = Some(now);
        }
        let mover = if self.game.turn() == Color::Black { Color::White } else { Color::Black };
        if self.net_color() == Some(mover) {
            if let Some((w, b)) = self.clock.as_ref().map(|c| (c.w, c.b)) {
                self.net_send(&format!("clock {} {}", w, b));
            }
        }
        if self.auto_flip && self.mode == Mode::Free {
            self.flipped = self.game.turn() == Color::Black;
        }
    }

    pub fn clock_tick(&mut self) {
        self.li_tick();
        self.rush_tick();
        let over = self.game.end().is_some();
        let white = self.game.head_turn() == Color::White;
        // the bot only thinks on the last position: bring the board back on its turn
        if let Mode::Bot(_, human) = self.mode {
            if self.clock.is_some() && !over && !self.game.at_head() && self.game.head_turn() != human {
                self.game.goto(self.game.moves.len());
                self.restart_search();
                self.refresh();
            }
        }
        let busy = self.review_busy;
        let mut flagged: Option<bool> = None;
        if let Some(c) = &mut self.clock {
            let now = Instant::now();
            if c.started && !over && !busy {
                if let Some(l) = c.last {
                    let before = c.get(white);
                    c.sub(white, now.duration_since(l).as_millis() as i64);
                    // once, when a clock drops under 20 seconds
                    if !self.st.ui.no_time_alert && before > 20_000 && c.get(white) <= 20_000 {
                        platform::play("check");
                    }
                    if c.get(white) <= 0 {
                        flagged = Some(white);
                    }
                }
                c.last = Some(now);
            } else {
                c.last = None;
            }
        }
        if let Some(w) = flagged {
            // over the network only the player whose time ran out declares it
            if let Some(mine) = self.net_color() {
                if (mine == Color::White) != w {
                    return;
                }
                self.net_send("flag");
            }
            self.flag_fall(w);
            return;
        }
        if let Some(ui) = self.ui() {
            self.set_clock_labels(&ui);
        }
    }

    pub fn flag_fall(&mut self, white_flagged: bool) {
        if let Some(c) = &mut self.clock {
            c.last = None;
            if white_flagged { c.w = 0 } else { c.b = 0 }
        }
        self.game.timeout(if white_flagged { Color::White } else { Color::Black });
        platform::play("game-end");
        self.trigger_end_fx();
        self.restart_search();
        self.refresh();
    }

    pub fn set_clock_labels(&self, ui: &MainWindow) {
        match &self.clock {
            None => {
                ui.set_top_time("".into());
                ui.set_bottom_time("".into());
            }
            Some(c) => {
                let top_white = self.flipped;
                let (tm, bm) = (c.get(top_white), c.get(!top_white));
                ui.set_top_time(clock::fmt(tm).into());
                ui.set_bottom_time(clock::fmt(bm).into());
                ui.set_top_low(tm < 20_000);
                ui.set_bottom_low(bm < 20_000);
            }
        }
    }

    // ---------------------------------------------------- engine download
    pub fn download_engine(&mut self) {
        if self.dl_busy {
            return;
        }
        self.dl_busy = true;
        self.dl_text = format!("{} …", self.x("dl-working"));
        self.refresh();
        let dest = format!("{}/engines", self.root);
        std::thread::spawn(move || {
            let r = dl::download_stockfish(&dest, |done, total| {
                let txt = if total > 0 { format!("{:.0}%  ({} / {} MB)", done as f64 * 100.0 / total as f64, done / 1_000_000, total / 1_000_000) } else { format!("{} MB", done / 1_000_000) };
                let _ = slint::invoke_from_event_loop(move || {
                    with_app(|a| {
                        a.dl_text = txt;
                        a.refresh();
                    });
                });
            });
            let _ = slint::invoke_from_event_loop(move || {
                with_app(|a| a.download_done(r));
            });
        });
    }

    fn download_done(&mut self, r: Result<String, String>) {
        self.dl_busy = false;
        match r {
            Ok(path) => {
                self.dl_text = self.x("dl-done").to_string();
                self.engine_present = true;
                self.engine_failed = false;
                self.st.engine_path = path.clone();
                self.save_settings();
                self.engine_name.clear();
                std::thread::spawn(move || {
                    let res = engine::engine().load(&path);
                    let _ = slint::invoke_from_event_loop(move || {
                        with_app(|a| {
                            match res {
                                Ok(st) => a.engine_name = st.name,
                                Err(e) => {
                                    logf(&format!("engine load: {}", e.message()));
                                    a.engine_failed = true;
                                }
                            }
                            a.restart_search();
                            a.refresh();
                        });
                    });
                });
            }
            Err(e) => {
                logf(&format!("download: {}", e));
                self.dl_text = format!("{}: {}", self.x("dl-failed"), e);
            }
        }
        self.refresh();
    }
}
