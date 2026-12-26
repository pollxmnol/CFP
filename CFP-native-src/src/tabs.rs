// Logic of the side-panel tabs: review, archive, Chess.com, live, openings,
// explorer, traps, editor and settings.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use shakmaty::Color;
use slint::{ModelRc, VecModel};

use crate::app::*;
use crate::engine::{self, engine, SearchOpts};
use crate::game::*;
use crate::review::{self, Ctx, Ev, Grade, Graded, Term};
use crate::{archive, chesscom, logf, perf, GRow, MainWindow, Row};

#[derive(Clone)]
pub struct MoveSnap {
    pub white: bool,
    pub uci: String,
    pub before_fen: String,
    pub after_fen: String,
    pub legal_before: usize,
    pub is_book: bool,
    pub capture: bool,
    pub to: u8,
}

pub fn grade_all(snaps: &[MoveSnap]) -> Vec<Option<Graded>> {
    let mut out = Vec::with_capacity(snaps.len());
    let mut prev: Option<(f64, bool, u8)> = None;
    for m in snaps {
        let ev_b = get_ev(&m.before_fen);
        let ev_a = get_ev(&m.after_fen);
        let recapture = prev.map(|p| p.1 && m.capture && p.2 == m.to).unwrap_or(false);
        let g = review::classify(&Ctx {
            white: m.white,
            uci: &m.uci,
            before_fen: &m.before_fen,
            is_book: m.is_book,
            legal_before: m.legal_before,
            ev_b: ev_b.as_ref(),
            ev_a: ev_a.as_ref(),
            prev_loss: prev.map(|p| p.0),
            is_recapture: recapture,
        });
        prev = Some((g.as_ref().map(|x| x.loss).unwrap_or(0.0), m.capture, m.to));
        out.push(g);
    }
    out
}

const CLASSES: [&str; 5] = ["all", "rapid", "blitz", "bullet", "daily"];
const RESULTS: [&str; 4] = ["all", "win", "loss", "draw"];
const SPEEDS: [(&str, u64); 3] = [("1×", 1800), ("2×", 900), ("4×", 450)];
const HASHES: [i32; 11] = [0, 16, 32, 64, 128, 256, 512, 1024, 2048, 4096, 8192];

fn jstr(v: &Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
}

fn pname(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Object(_) => jstr(v, "username"),
        _ => String::new(),
    }
}

fn prating(g: &Value, side: &str, flat: &str) -> i64 {
    g.get(side).and_then(|x| x.get("rating")).and_then(|x| x.as_i64()).or_else(|| g.get(flat).and_then(|x| x.as_i64())).unwrap_or(0)
}

impl App {
    // ----------------------------------------------------------- refresh
    pub fn refresh_tabs(&mut self, ui: &MainWindow) {
        match self.tab {
            2 => self.fill_review(ui),
            3 => self.fill_archive(ui),
            4 => self.fill_cc(ui),
            5 => self.fill_live(ui),
            6 => self.fill_openings(ui),
            7 => self.fill_explorer(ui),
            8 => self.fill_traps(ui),
            9 => self.fill_editor(ui),
            10 => self.fill_settings(ui),
            _ => {}
        }
    }

    // ------------------------------------------------------------ review
    pub fn snapshots(&self) -> Vec<MoveSnap> {
        let sans: Vec<String> = self.game.moves.iter().map(|m| m.san.clone()).collect();
        self.game
            .moves
            .iter()
            .enumerate()
            .map(|(i, m)| MoveSnap {
                white: parse_fen(&self.game.fen_at(i)).map(|p| shakmaty::Position::turn(&p) == Color::White).unwrap_or(true),
                uci: m.uci.clone(),
                before_fen: self.game.fen_at(i),
                after_fen: self.game.fen_at(i + 1),
                legal_before: self.game.legal_count_at(i),
                is_book: self.game.from_standard_start() && self.book.node_for(&sans[..=i]).is_some(),
                capture: m.capture,
                to: m.to,
            })
            .collect()
    }

    pub fn start_review(&mut self, kind: u8) {
        if self.game.moves.is_empty() {
            let m = self.x("review-no-moves");
            self.toast(m);
            return;
        }
        // the review engine only knows ordinary chess
        if self.game.variant != 0 {
            let m = self.x("review-variant");
            self.toast(m);
            return;
        }
        if self.review_busy {
            return;
        }
        if crate::lichess::LIVE.load(std::sync::atomic::Ordering::SeqCst) {
            let m = self.x("li-busy");
            self.toast(m);
            return;
        }
        if (self.clock.is_some() || self.net.is_some()) && self.game.end().is_none() {
            let m = self.x("review-after-game");
            self.toast(m);
            return;
        }
        if !self.engine_present {
            let m = self.x("no-engine-s");
            self.toast(m);
            return;
        }
        self.review_busy = true;
        self.review_kind = kind;
        self.cancel.store(true, Ordering::Relaxed);
        self.gen += 1;
        self.thinking = false;
        let rcancel = Arc::new(AtomicBool::new(false));
        self.review_cancel = rcancel.clone();
        let k = perf::mode_params(if kind == 1 { "deep" } else { "quick" }, &self.sys);
        let rv = k.review;
        let snaps = self.snapshots();
        let n = snaps.len();
        let fens: Vec<String> = (0..=n).map(|i| self.game.fen_at(i)).collect();
        let term: Vec<u8> = (0..=n).map(|i| if i == 0 { 0 } else { self.game.terminal_at(i) }).collect();
        let syz = self.st.syzygy.clone();
        let gid = self.game_id;
        if let Some(ui) = self.ui() {
            ui.set_review_busy(true);
            ui.set_review_progress(0.0);
        }
        self.refresh();

        std::thread::spawn(move || {
            for i in 1..=n {
                if term[i] != 0 {
                    put_ev(&fens[i], Ev {
                        white_to_move: fens[i].split(' ').nth(1) == Some("w"),
                        depth: 99,
                        lines: vec![],
                        terminal: Some(if term[i] == 1 { Term::Mate } else { Term::Draw }),
                        cap_ms: 0,
                    });
                }
            }
            let tasks: Vec<usize> = (0..=n).filter(|&i| term[i] == 0 && !satisfied(&fens[i], rv.depth, rv.movetime)).collect();
            let mut total = tasks.len().max(1);
            let mut done = 0usize;
            let mut errors = 0;
            let progress = move |d: usize, t: usize| {
                let _ = slint::invoke_from_event_loop(move || {
                    with_app(|a| a.review_progress(d, t));
                });
            };
            progress(0, total);
            let search = |fen: &str, depth: i32, movetime: i32, errors: &mut i32| {
                let opts = SearchOpts { depth, movetime, multipv: rv.multipv, threads: k.threads, hash: k.hash, syzygy: syz.clone(), elo: 0 };
                let mut lines: Vec<crate::engine::Info> = vec![];
                let r = engine().search(fen, &opts, rcancel.clone(), |info| {
                    let i = (info.multipv.max(1) - 1) as usize;
                    if lines.len() <= i {
                        lines.resize(i + 1, crate::engine::Info::default());
                    }
                    lines[i] = info.clone();
                });
                if rcancel.load(Ordering::Relaxed) {
                    return;
                }
                match r {
                    Ok(_) => {
                        if let Some(mut ev) = ev_from_infos(fen, &lines) {
                            if ev.depth < depth {
                                ev.cap_ms = movetime as i64;
                            }
                            put_ev(fen, ev);
                        }
                    }
                    Err(e) => {
                        logf(&format!("review search: {}", e.message()));
                        *errors += 1;
                    }
                }
            };
            for &i in &tasks {
                if rcancel.load(Ordering::Relaxed) || errors >= 3 {
                    break;
                }
                search(&fens[i], rv.depth, rv.movetime, &mut errors);
                done += 1;
                progress(done, total);
            }
            let aborted = |e: i32| rcancel.load(Ordering::Relaxed) || e >= 3;
            let mut grades = if !aborted(errors) { grade_all(&snaps) } else { vec![] };
            if !aborted(errors) && rv.verify {
                let flagged: Vec<usize> = grades
                    .iter()
                    .enumerate()
                    .filter(|(_, g)| matches!(g.as_ref().map(|x| x.grade), Some(Grade::Blunder | Grade::Mistake | Grade::Miss | Grade::MissedWin | Grade::Brilliant | Grade::Great | Grade::Tricky)))
                    .map(|(i, _)| i)
                    .take(12)
                    .collect();
                let mut extra: Vec<String> = vec![];
                for i in flagged {
                    extra.push(fens[i].clone());
                    if term[i + 1] == 0 {
                        extra.push(fens[i + 1].clone());
                    }
                }
                extra.sort();
                extra.dedup();
                total += extra.len();
                for f in extra {
                    if aborted(errors) {
                        break;
                    }
                    search(&f, rv.depth + 2, (rv.movetime as f32 * 1.5) as i32, &mut errors);
                    done += 1;
                    progress(done, total);
                }
                if !aborted(errors) {
                    grades = grade_all(&snaps);
                }
            }
            let cancelled = aborted(errors);
            let eng_err = errors >= 3;
            let _ = slint::invoke_from_event_loop(move || {
                with_app(|a| a.review_finished(gid, kind, cancelled, eng_err, grades));
            });
        });
    }

    pub fn review_progress(&mut self, d: usize, t: usize) {
        if let Some(ui) = self.ui() {
            ui.set_review_progress(d as f32 / t.max(1) as f32);
            ui.set_review_text(format!("{} / {}", d, t).into());
        }
    }

    pub fn review_finished(&mut self, gid: u64, kind: u8, cancelled: bool, eng_err: bool, grades: Vec<Option<Graded>>) {
        if gid != self.game_id {
            return;
        }
        self.review_busy = false;
        if let Some(ui) = self.ui() {
            ui.set_review_busy(false);
        }
        if cancelled {
            let m = if eng_err { self.x("engine-down") } else { self.x("review-cancelled") };
            self.toast(m);
        } else {
            self.grades = grades;
            self.grades_sig = self.sig();
            self.has_report = true;
            self.rep_open.clear();
            for (i, g) in Grade::ORDER.iter().enumerate() {
                if g.bad() || matches!(g, Grade::Brilliant | Grade::Great | Grade::Tricky) {
                    self.rep_open.insert(i);
                }
            }
            self.tab = 2;
            let m = self.x("review-done");
            self.toast(m);
            self.save_to_archive(kind);
        }
        self.restart_search();
        self.refresh();
    }

    fn summary(&self) -> review::Summary {
        let moves: Vec<(bool, Option<(Grade, f64)>)> = self
            .game
            .moves
            .iter()
            .enumerate()
            .map(|(i, _)| (i % 2 == 0 && self.root_white() || i % 2 == 1 && !self.root_white(), self.grade_at(i).map(|g| (g.grade, g.loss))))
            .collect();
        review::summarize(&moves)
    }

    fn root_white(&self) -> bool {
        self.game.fen_at(0).split(' ').nth(1) == Some("w")
    }

    fn fill_review(&mut self, ui: &MainWindow) {
        let have = self.has_report && self.grades_sig == self.sig();
        ui.set_has_report(have);
        if !have {
            ui.set_grade_rows(ModelRc::new(VecModel::from(Vec::<GRow>::new())));
            let (m, h) = finish_rows(vec![]);
            ui.set_rep_rows(m);
            ui.set_rep_h(h);
            return;
        }
        let sum = self.summary();
        let fmt = |a: Option<f64>| a.map(|x| format!("{:.1}", x)).unwrap_or_else(|| "—".into());
        ui.set_acc_w(fmt(sum.w.acc).into());
        ui.set_acc_b(fmt(sum.b.acc).into());
        let tier = |a: Option<f64>| match a {
            Some(x) if x >= 90.0 => col(0x58c470),
            Some(x) if x >= 80.0 => col(0xa4c84a),
            Some(x) if x >= 65.0 => col(0xf0c040),
            Some(_) => col(0xff8a5c),
            None => slint::Color::from_argb_u8(0, 0, 0, 0),
        };
        ui.set_accw_col(tier(sum.w.acc));
        ui.set_accb_col(tier(sum.b.acc));
        let rate = |a: Option<f64>| a.map(|x| review::est_rating(x).to_string()).unwrap_or_else(|| "—".into());
        ui.set_rate_w(rate(sum.w.acc).into());
        ui.set_rate_b(rate(sum.b.acc).into());

        // evaluation graph: white's share of the win chance over the game
        let n = self.game.moves.len();
        let mut d = String::from("M 0 60");
        for i in 0..=n {
            let w = get_ev(&self.game.fen_at(i)).and_then(|e| review::ev_win(&e, true)).unwrap_or(50.0);
            let x = if n == 0 { 0.0 } else { 400.0 * i as f64 / n as f64 };
            d += &format!(" L {:.1} {:.1}", x, (100.0 - w) * 0.6);
        }
        d += " L 400 60 Z";
        ui.set_graph_cmd(d.into());
        ui.set_graph_marker(if n == 0 { 0.0 } else { self.game.view as f32 / n as f32 });

        // summary table (one row per grade, like a game-review card)
        let order = [Grade::Brilliant, Grade::Great, Grade::Best, Grade::Excellent, Grade::Good, Grade::Tricky, Grade::Book, Grade::Forced, Grade::Inaccuracy, Grade::Mistake, Grade::Miss, Grade::MissedWin, Grade::Blunder];
        let (tw, tb) = (sum.w.counts.values().sum::<u32>().max(1) as f32, sum.b.counts.values().sum::<u32>().max(1) as f32);
        let mut grows = vec![];
        for g in order {
            let gi = Grade::ORDER.iter().position(|x| *x == g).unwrap_or(0);
            let (cw, cb) = (*sum.w.counts.get(g.key()).unwrap_or(&0), *sum.b.counts.get(g.key()).unwrap_or(&0));
            grows.push(GRow {
                id: gi as i32,
                label: self.x(&format!("g-{}", g.key())).into(),
                icon: self.icon_imgs.get(gi).cloned().unwrap_or_default(),
                col: col(g.color()),
                w: cw as i32,
                b: cb as i32,
                sel: self.rep_filter == Some(gi),
                side: if self.rep_filter == Some(gi) { self.rep_side } else { 0 },
                wf: cw as f32 / tw,
                bf: cb as f32 / tb,
            });
        }
        ui.set_grade_rows(ModelRc::new(VecModel::from(grows)));

        // list of moves: the chosen grade, or the key moments
        let root_white = self.root_white();
        let start_no = parse_fen(&self.game.fen_at(0)).map(|p| shakmaty::Position::fullmoves(&p).get()).unwrap_or(1) as usize;
        let key = |g: Grade| matches!(g, Grade::Brilliant | Grade::Great | Grade::Tricky | Grade::Inaccuracy | Grade::Mistake | Grade::Miss | Grade::Blunder | Grade::MissedWin);
        let mut rows: Vec<Row> = vec![];
        for i in 0..n {
            let gr = match self.grade_at(i) {
                Some(g) => g,
                None => continue,
            };
            let gi = Grade::ORDER.iter().position(|x| *x == gr.grade).unwrap_or(0);
            let white = (i % 2 == 0) == root_white;
            let show = match self.rep_filter {
                Some(f) => f == gi && (self.rep_side == 0 || white == (self.rep_side == 1)),
                None => key(gr.grade),
            };
            if !show {
                continue;
            }
            let no = start_no + (i + if root_white { 0 } else { 1 }) / 2;
            let san = &self.game.moves[i].san;
            let title = if white { format!("{}. {}", no, san) } else { format!("{}… {}", no, san) };
            let sub = if gr.best_san.is_empty() { String::new() } else { format!("↳ {}", gr.best_san) };
            let right = if gr.loss >= 1.0 { format!("−{:.0}", gr.loss) } else { String::new() };
            let mut r = row(i as i32, 2, &title, &sub, &right);
            r.tone = if gr.grade.bad() { -1 } else { 0 };
            r.icon = self.icon_imgs.get(gi).cloned().unwrap_or_default();
            r.has_icon = true;
            rows.push(r);
        }
        ui.set_key_title(match self.rep_filter {
            Some(f) => {
                let name = self.x(&format!("g-{}", Grade::ORDER[f].key()));
                let tr = crate::i18n::t(self.lang);
                match self.rep_side {
                    1 => format!("{} · {}", name, tr.white),
                    2 => format!("{} · {}", name, tr.black),
                    _ => name.to_string(),
                }
            }
            None => self.x("key-moments").to_string(),
        }.into());
        let (m, h) = finish_rows(rows);
        ui.set_rep_rows(m);
        ui.set_rep_h(h);
    }

    pub fn grade_click(&mut self, gi: i32, side: i32) {
        let gi = gi.max(0) as usize;
        // clicking the same choice again clears the filter
        let same = self.rep_filter == Some(gi) && self.rep_side == side;
        self.rep_filter = if same { None } else { Some(gi) };
        self.rep_side = if same { 0 } else { side };
        self.refresh();
    }

    pub fn rep_click(&mut self, id: i32) {
        if id >= 0 {
            self.goto(id as usize + 1);
        }
    }

    pub fn graph_click(&mut self, frac: f32) {
        let n = self.game.moves.len();
        if n > 0 {
            self.goto(((frac.clamp(0.0, 1.0) * n as f32).round() as usize).min(n));
        }
    }

    // ---------------------------------------------------------- archive
    /// Describes a game played or loaded on this computer (not from Chess.com).
    /// `prev` is its archive entry when it was re-opened from the archive.
    fn local_entry(&self, prev: Option<Value>) -> Value {
        let mut g = match prev {
            Some(g) => g,
            None => {
                let (white, black, my_color, me) = match self.mode {
                    Mode::Bot(bi, h) => {
                        let bot = self.bots[bi].name.clone();
                        let you = "You".to_string();
                        if h == Color::White { (you, bot, "white", Some(h)) } else { (bot, you, "black", Some(h)) }
                    }
                    Mode::Free => ("White".to_string(), "Black".to_string(), "white", None),
                };
                let result = match (me, self.game.end()) {
                    (Some(me), Some(End::Checkmate(w) | End::Resign(w) | End::Timeout(w) | End::Variant(w))) => if w == me { "win" } else { "loss" },
                    (Some(_), Some(_)) => "draw",
                    _ => "",
                };
                let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                let opening = (0..=self.game.moves.len())
                    .rev()
                    .find_map(|i| self.openings.get(&fen_key(&self.game.fen_at(i))).cloned())
                    .unwrap_or_default();
                serde_json::json!({
                    "source": "local", "player": "local", "white": white, "black": black, "myColor": my_color,
                    "result": result, "date": crate::chesscom::fmt_date(secs),
                    "timeClass": if me.is_some() { "bot" } else { "local" }, "opening": opening,
                })
            }
        };
        // same names, start position and moves = same game: a new review replaces the old one
        let mut key = format!("{}|{}|{}", jstr(&g, "white"), jstr(&g, "black"), self.game.fen_at(0));
        for m in &self.game.moves {
            key.push('|');
            key.push_str(&m.uci);
        }
        g["uuid"] = Value::String(archive::local_id(&key));
        g
    }

    pub fn save_to_archive(&mut self, kind: u8) {
        let g = match self.cc_current.clone() {
            Some(g) if jstr(&g, "source") != "local" => g,
            other => self.local_entry(other),
        };
        let sum = self.summary();
        let counts = |s: &review::SideSum| -> Value {
            let mut m = serde_json::Map::new();
            for (k, v) in &s.counts {
                m.insert(k.to_string(), json!(v));
            }
            Value::Object(m)
        };
        let root_white = self.root_white();
        let moves: Vec<Value> = self
            .game
            .moves
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let gr = self.grade_at(i);
                json!({
                    "i": i, "san": m.san, "color": if (i % 2 == 0) == root_white { "w" } else { "b" },
                    "key": gr.map(|x| x.grade.key()), "loss": gr.map(|x| x.loss.round() as i64).unwrap_or(0),
                    "bestSan": gr.map(|x| x.best_san.clone()).unwrap_or_default()
                })
            })
            .collect();
        let wn = pname(g.get("white").unwrap_or(&Value::Null));
        let bn = pname(g.get("black").unwrap_or(&Value::Null));
        // an entry re-opened from the archive keeps its owner
        let saved = jstr(&g, "player");
        let player = if !saved.is_empty() { saved } else if !self.cc.user.is_empty() { self.cc.user.clone() } else { wn.clone() };
        let my_color = { let c = jstr(&g, "myColor"); if c.is_empty() { "white".to_string() } else { c } };
        let result = { let r = jstr(&g, "myResult"); if r.is_empty() { jstr(&g, "result") } else { r } };
        let payload = json!({
            "source": jstr(&g, "source"), "uuid": jstr(&g, "uuid"), "url": jstr(&g, "url"), "player": player.to_lowercase(),
            "white": wn, "black": bn,
            "whiteRating": prating(&g, "white", "whiteRating"), "blackRating": prating(&g, "black", "blackRating"),
            "myColor": my_color,
            "result": result,
            "date": jstr(&g, "date"), "timeClass": jstr(&g, "timeClass"), "timeControl": jstr(&g, "timeControl"),
            "opening": jstr(&g, "opening"), "eco": jstr(&g, "eco"),
            "pgn": self.game.pgn(&wn, &bn),
            "review": { "kind": if kind == 1 { "deep" } else { "quick" }, "wAcc": sum.w.acc, "bAcc": sum.b.acc,
                        "counts": { "w": counts(&sum.w), "b": counts(&sum.b) }, "moves": moves }
        });
        let m = if archive::save(payload).is_ok() { self.x("archived") } else { self.x("archive-failed") };
        self.toast(m);
    }

    pub fn load_archive(&mut self) {
        let player = if self.arch_player_i == 0 { String::new() } else { self.arch_players.get(self.arch_player_i - 1).cloned().unwrap_or_default() };
        let v = archive::list(&player);
        self.arch_items = v.get("items").and_then(|x| x.as_array()).cloned().unwrap_or_default();
        let players: Vec<String> = v
            .get("players")
            .and_then(|x| x.as_array())
            .map(|a| a.iter().map(|p| match p { Value::String(s) => s.clone(), _ => jstr(p, "player") }).filter(|s| !s.is_empty()).collect())
            .unwrap_or_default();
        if !players.is_empty() || player.is_empty() {
            self.arch_players = players;
        }
    }

    fn fill_archive(&mut self, ui: &MainWindow) {
        let name = if self.arch_player_i == 0 { self.x("all-players").to_string() } else { self.arch_players.get(self.arch_player_i - 1).cloned().unwrap_or_default() };
        ui.set_arch_player(name.into());
        let mut rows = vec![];
        for (i, g) in self.arch_items.iter().enumerate() {
            let title = format!("{}  vs  {}", jstr(g, "white"), jstr(g, "black"));
            let rv = g.get("review");
            // no accuracy when every move was from the book or forced
            let acc = |k: &str| rv.and_then(|r| r.get(k)).and_then(|x| x.as_f64()).map(|a| format!("{:.0}", a)).unwrap_or_else(|| "—".to_string());
            let sub = format!("{} · {} {} · {}", jstr(g, "date"), jstr(g, "timeClass"), jstr(g, "timeControl"), jstr(g, "opening"));
            let mut r = row(i as i32, 0, &title, &sub, &format!("{} · {}", acc("wAcc"), acc("bAcc")));
            r.h = 72.0;
            r.btn1 = self.x("open").into();
            r.btn2 = self.x("delete").into();
            let res = jstr(g, "result");
            r.tone = if res == "win" { 1 } else if res == "loss" { -1 } else { 0 };
            rows.push(r);
        }
        let (m, h) = finish_rows(rows);
        ui.set_arch_rows(m);
        ui.set_arch_h(h);
    }

    pub fn arch_player_next(&mut self) {
        self.arch_player_i = (self.arch_player_i + 1) % (self.arch_players.len() + 1);
        self.load_archive();
        self.refresh();
    }

    pub fn arch_open(&mut self, i: usize) {
        let id = match self.arch_items.get(i) {
            Some(g) => jstr(g, "id"),
            None => return,
        };
        let g = match archive::get(&id) {
            Some(g) => g,
            None => return,
        };
        let pgn = jstr(&g, "pgn");
        let mut game = match Game::from_pgn(&pgn) {
            Ok(g) => g,
            Err(_) => {
                let m = self.tr().invalid;
                self.toast(m);
                return;
            }
        };
        game.goto(game.moves.len());
        self.new_game_state(game);
        self.mode = Mode::Free;
        self.flipped = jstr(&g, "myColor") == "black";
        // grades come straight from the saved review
        let mvs = g.get("review").and_then(|r| r.get("moves")).and_then(|m| m.as_array()).cloned().unwrap_or_default();
        self.grades = mvs
            .iter()
            .map(|m| {
                Grade::from_key(&jstr(m, "key")).map(|gr| Graded { grade: gr, loss: m.get("loss").and_then(|x| x.as_f64()).unwrap_or(0.0), best_san: jstr(m, "bestSan") })
            })
            .collect();
        self.grades_sig = self.sig();
        self.has_report = !self.grades.is_empty();
        self.cc_current = Some(g);
        self.tab = if self.has_report { 2 } else { 1 };
        self.restart_search();
        self.refresh();
    }

    pub fn arch_delete(&mut self, i: usize) {
        if let Some(g) = self.arch_items.get(i) {
            archive::delete(&jstr(g, "id"));
            self.arch_player_i = 0;
            self.load_archive();
            let m = self.x("deleted");
            self.toast(m);
            self.refresh();
        }
    }

    // ---------------------------------------------------------- chess.com
    fn fill_cc(&mut self, ui: &MainWindow) {
        ui.set_cc_class(self.x(&format!("class-{}", CLASSES[self.cc.class_i])).into());
        ui.set_cc_result(self.x(&format!("res-{}", RESULTS[self.cc.result_i])).into());
        ui.set_cc_card(self.cc.card.clone().into());
        ui.set_cc_status(self.cc.status.clone().into());
        ui.set_cc_more(self.cc.has_more);
        ui.set_cc_watching(self.cc.watching);
        ui.set_cc_speed(SPEEDS[self.cc.speed_i].0.into());
        let rows = self.game_rows(&self.cc.games.clone(), 0);
        let (m, h) = finish_rows(rows);
        ui.set_cc_rows(m);
        ui.set_cc_h(h);
    }

    fn game_rows(&self, games: &[Value], base: i32) -> Vec<Row> {
        let mut rows = vec![];
        for (i, g) in games.iter().enumerate() {
            let (w, b) = (pname(g.get("white").unwrap_or(&Value::Null)), pname(g.get("black").unwrap_or(&Value::Null)));
            let (wr, br) = (prating(g, "white", "whiteRating"), prating(g, "black", "blackRating"));
            let title = format!("{} ({})  vs  {} ({})", w, wr, b, br);
            let mut sub = format!("{} · {} {}", jstr(g, "date"), jstr(g, "timeClass"), jstr(g, "timeControl"));
            let op = jstr(g, "opening");
            if !op.is_empty() {
                sub += &format!(" · {}", op);
            }
            let res = jstr(g, "myResult");
            let right = match res.as_str() { "win" => "1", "loss" => "0", "" => "", _ => "½" };
            let mut r = row(base + i as i32, 0, &title, &sub, right);
            r.h = 72.0;
            r.tone = if res == "win" { 1 } else if res == "loss" { -1 } else { 0 };
            r.btn1 = self.x("watch").into();
            r.btn2 = self.x("review").into();
            rows.push(r);
        }
        rows
    }

    pub fn cc_search(&mut self, more: bool) {
        let user = if more { self.cc.user.clone() } else { self.ui().map(|u| u.get_t_cc().to_string()).unwrap_or_default().trim().to_string() };
        if user.is_empty() {
            self.cc.status = self.x("cc-nouser").to_string();
            self.refresh();
            return;
        }
        if self.cc.busy {
            return;
        }
        self.cc.busy = true;
        self.cc.user = user.clone();
        self.st.cc_user = user.clone();
        self.save_settings();
        if !more {
            self.cc.offset = 0;
            self.cc.games.clear();
            self.cc.card.clear();
        }
        self.cc.status = self.x("cc-searching").to_string();
        let (class, result, offset) = (CLASSES[self.cc.class_i].to_string(), RESULTS[self.cc.result_i].to_string(), self.cc.offset);
        self.refresh();
        std::thread::spawn(move || {
            let c = chesscom::client();
            let prof = if more { None } else { Some(c.profile(&user).map(|p| (p, c.stats(&user).unwrap_or_else(|_| json!({}))))) };
            let games = c.games(&user, 20, offset, &class, &result);
            let _ = slint::invoke_from_event_loop(move || {
                with_app(|a| a.cc_done(more, prof, games));
            });
        });
    }

    fn cc_done(&mut self, more: bool, prof: Option<Result<(Value, Value), chesscom::ApiError>>, games: Result<Value, chesscom::ApiError>) {
        self.cc.busy = false;
        if let Some(p) = prof {
            match p {
                Ok((profile, stats)) => {
                    let name = { let n = jstr(&profile, "username"); if n.is_empty() { self.cc.user.clone() } else { n } };
                    let r = |k: &str| stats.get(k).and_then(|v| v.get("last")).and_then(|v| v.get("rating")).and_then(|v| v.as_i64());
                    let mut parts = vec![name];
                    for (lab, key) in [("rapid", "chess_rapid"), ("blitz", "chess_blitz"), ("bullet", "chess_bullet"), ("daily", "chess_daily")] {
                        if let Some(v) = r(key) {
                            parts.push(format!("{} {}", lab, v));
                        }
                    }
                    self.cc.card = parts.join("  ·  ");
                }
                Err(e) => {
                    logf(&format!("Chess.com profile request failed: {}", e.message()));
                    self.cc.status = (if e.code() == "not_found" { self.x("cc-notfound") } else { self.x("cc-error") }).to_string();
                    self.refresh();
                    return;
                }
            }
        }
        match games {
            Ok(v) => {
                let items = v.get("items").and_then(|x| x.as_array()).cloned().unwrap_or_default();
                self.cc.offset += items.len();
                if !more {
                    self.cc.games.clear();
                }
                self.cc.games.extend(items);
                self.cc.has_more = v.get("hasMore").and_then(|x| x.as_bool()).unwrap_or(false);
                self.cc.status = format!("{} {}", self.cc.games.len(), self.x("cc-games"));
            }
            Err(e) => {
                logf(&format!("Chess.com games request failed: {}", e.message()));
                self.cc.status = (if e.code() == "not_found" { self.x("cc-notfound") } else { self.x("cc-error") }).to_string();
            }
        }
        self.refresh();
    }

    /// Opens a game (from Chess.com / live) on the board.
    pub fn open_game_value(&mut self, g: Value, to_end: bool) -> bool {
        let pgn = jstr(&g, "pgn");
        let mut game = match Game::from_pgn(&pgn) {
            Ok(g) => g,
            Err(_) => {
                let m = self.tr().invalid;
                self.toast(m);
                return false;
            }
        };
        if to_end {
            game.goto(game.moves.len());
        }
        self.cc_stop_watch();
        self.new_game_state(game);
        self.mode = Mode::Free;
        self.flipped = jstr(&g, "myColor") == "black";
        self.cc_current = Some(g);
        true
    }

    pub fn cc_watch(&mut self, i: usize) {
        if let Some(g) = self.cc.games.get(i).cloned() {
            if self.open_game_value(g, false) {
                self.cc.watching = true;
                self.cc.status = self.x("watching").to_string();
                let delay = SPEEDS[self.cc.speed_i].1;
                self.cc.timer.start(slint::TimerMode::Repeated, Duration::from_millis(delay), || {
                    with_app(|a| a.watch_step());
                });
                self.tab = 4;
                self.restart_search();
                self.refresh();
            }
        }
    }

    fn watch_step(&mut self) {
        if self.game.view >= self.game.moves.len() {
            self.cc_stop_watch();
            self.refresh();
        } else {
            let v = self.game.view + 1;
            self.goto(v);
        }
    }

    pub fn cc_stop_watch(&mut self) {
        self.cc.timer.stop();
        if self.cc.watching {
            self.cc.watching = false;
            self.cc.status.clear();
        }
    }

    pub fn cc_review(&mut self, i: usize) {
        if let Some(g) = self.cc.games.get(i).cloned() {
            if self.open_game_value(g, true) {
                let kind = self.st.cc_kind as u8;
                self.start_review(kind);
            }
        }
    }

    #[cfg(feature = "shot")]
    pub fn cc_fake(&mut self) {
        let mk = |w: &str, b: &str, res: &str| {
            json!({"uuid": format!("{}{}", w, b), "white": {"username": w, "rating": 2850}, "black": {"username": b, "rating": 2800},
                   "myColor": "white", "myResult": res, "date": "2026-12-01", "timeClass": "blitz", "timeControl": "180+0",
                   "opening": "Sicilian Defense", "pgn": "1. e4 c5 2. Nf3 d6 3. d4 cxd4 4. Nxd4 Nf6 5. Nc3 a6 6. Bg5 e6 *"})
        };
        self.cc.games = vec![mk("magnus", "hikaru", "win"), mk("hikaru", "magnus", "loss"), mk("nepo", "magnus", "draw")];
        self.cc.card = "magnus  ·  rapid 2850  ·  blitz 2830  ·  bullet 2900".to_string();
        self.cc.status = "3 games".to_string();
        self.cc.has_more = true;
        self.cc.user = "magnus".to_string();
        self.live.card = "magnus\n● online  ·  blitz 2830".to_string();
        self.live.games = self.cc.games.clone();
    }

    pub fn cc_speed_next(&mut self) {
        self.cc.speed_i = (self.cc.speed_i + 1) % SPEEDS.len();
        if self.cc.watching {
            let delay = SPEEDS[self.cc.speed_i].1;
            self.cc.timer.start(slint::TimerMode::Repeated, Duration::from_millis(delay), || {
                with_app(|a| a.watch_step());
            });
        }
        self.refresh();
    }

    // -------------------------------------------------------------- live
    pub fn live_toggle(&mut self) {
        if self.live.watching {
            self.live.stop.store(true, Ordering::Relaxed);
            self.live.watching = false;
            self.refresh();
            return;
        }
        let user = self.ui().map(|u| u.get_t_live().to_string()).unwrap_or_default().trim().trim_start_matches('@').to_string();
        if user.is_empty() {
            self.live.card = self.x("cc-nouser").to_string();
            self.refresh();
            return;
        }
        self.cc.user = user.clone();
        self.live.watching = true;
        self.live.first = true;
        self.live.seen.clear();
        self.live.stop = Arc::new(AtomicBool::new(false));
        let stop = self.live.stop.clone();
        self.live.card = self.x("cc-searching").to_string();
        self.refresh();
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let r = chesscom::client().live(&user);
                let st2 = stop.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if !st2.load(Ordering::Relaxed) {
                        with_app(|a| a.apply_live(r));
                    }
                });
                for _ in 0..12 {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        });
    }

    fn apply_live(&mut self, r: Result<Value, chesscom::ApiError>) {
        let v = match r {
            Ok(v) => v,
            Err(e) => {
                logf(&format!("Chess.com live request failed: {}", e.message()));
                self.live.card = (if e.code() == "not_found" { self.x("cc-notfound") } else { self.x("cc-error") }).to_string();
                if e.code() == "not_found" {
                    self.live.stop.store(true, Ordering::Relaxed);
                    self.live.watching = false;
                }
                self.refresh();
                return;
            }
        };
        let online = v.get("online").and_then(|x| x.as_bool()).unwrap_or(false);
        let rt = |k: &str| v.get("ratings").and_then(|r| r.get(k)).and_then(|r| r.get("rating")).and_then(|x| x.as_i64());
        let mut parts = vec![format!("{} {}", if online { "●" } else { "○" }, self.x(if online { "online" } else { "offline" }))];
        for k in ["rapid", "blitz", "bullet", "daily"] {
            if let Some(x) = rt(k) {
                parts.push(format!("{} {}", k, x));
            }
        }
        self.live.card = format!("{}\n{}", jstr(&v, "username"), parts.join("  ·  "));
        let mut games: Vec<Value> = vec![];
        let ongoing = v.get("ongoing").and_then(|x| x.as_array()).cloned().unwrap_or_default();
        let recent = v.get("recent").and_then(|x| x.as_array()).cloned().unwrap_or_default();
        let n_ong = ongoing.len();
        games.extend(ongoing);
        games.extend(recent.iter().take(12).cloned());
        // auto-review finished games that appeared while we were watching
        let mut to_review: Option<Value> = None;
        for g in &recent {
            let id = { let u = jstr(g, "uuid"); if u.is_empty() { jstr(g, "url") } else { u } };
            if id.is_empty() {
                continue;
            }
            if self.live.seen.insert(id) && !self.live.first && self.live.auto && to_review.is_none() {
                to_review = Some(g.clone());
            }
        }
        self.live.first = false;
        self.live.games = games;
        let _ = n_ong;
        if let Some(g) = to_review {
            // never replace a game that is still being played
            let playing = (self.net.is_some() || self.clock.is_some() || matches!(self.mode, Mode::Bot(..))) && self.game.end().is_none();
            if !playing && !self.review_busy && self.open_game_value(g, true) {
                self.start_review(self.st.cc_kind as u8);
            }
        }
        self.refresh();
    }

    fn fill_live(&mut self, ui: &MainWindow) {
        ui.set_live_card(self.live.card.clone().into());
        ui.set_live_watching(self.live.watching);
        ui.set_live_auto(self.live.auto);
        let games = self.live.games.clone();
        let n_ong = games.iter().take_while(|g| g.get("isLive").and_then(|x| x.as_bool()).unwrap_or(false)).count();
        let mut rows: Vec<Row> = vec![];
        let gr = self.game_rows(&games, 0);
        for (i, r) in gr.into_iter().enumerate() {
            if i == 0 && n_ong > 0 {
                rows.push(row(-1, 1, self.x("ongoing"), "", ""));
            }
            if i == n_ong && games.len() > n_ong {
                rows.push(row(-1, 1, self.x("recent"), "", ""));
            }
            rows.push(r);
        }
        let (m, h) = finish_rows(rows);
        ui.set_live_rows(m);
        ui.set_live_h(h);
    }

    pub fn live_open(&mut self, i: i32, review: bool) {
        if let Some(g) = self.live.games.get(i.max(0) as usize).cloned() {
            if self.open_game_value(g, true) {
                if review {
                    self.start_review(self.st.cc_kind as u8);
                } else {
                    self.restart_search();
                    self.refresh();
                }
            }
        }
    }

    // ---------------------------------------------- openings / explorer / traps
    fn fill_openings(&mut self, ui: &MainWindow) {
        let q = ui.get_t_open().to_string().to_lowercase();
        let side = ["", "white", "black"][self.open_side];
        ui.set_open_side(self.x(["side-all", "side-white", "side-black"][self.open_side]).into());
        self.open_items.clear();
        let mut rows = vec![];
        for (i, o) in crate::data::OPENINGS.iter().enumerate() {
            if !q.is_empty() && !o.name.to_lowercase().contains(&q) && !o.moves.to_lowercase().starts_with(&q) {
                continue;
            }
            if !o.favors_side(side) {
                continue;
            }
            let mut r = row(self.open_items.len() as i32, 0, &o.name, &o.moves, &format!("{:.0}% · {:.0}%", o.white_win, o.black_win));
            r.bar = (o.white_win / 100.0) as f32;
            rows.push(r);
            self.open_items.push(i);
            if rows.len() >= 80 {
                break;
            }
        }
        let (m, h) = finish_rows(rows);
        ui.set_open_rows(m);
        ui.set_open_h(h);
    }

    pub fn open_click(&mut self, i: usize) {
        if let Some(&oi) = self.open_items.get(i) {
            let mv = crate::data::OPENINGS[oi].moves.clone();
            self.load_san_line(&mv);
        }
    }

    fn fill_explorer(&mut self, ui: &MainWindow) {
        let sans: Vec<String> = self.game.moves.iter().take(self.game.view).map(|m| m.san.clone()).collect();
        ui.set_exp_line(if sans.is_empty() { self.x("explorer-start").to_string() } else { sans.join(" ") }.into());
        self.exp_moves.clear();
        let mut rows = vec![];
        if let Some(n) = self.book.node_for(&sans).filter(|_| self.game.from_standard_start()) {
            let total = self.book.nodes[n].count.max(1) as f64;
            let mut ch: Vec<(&String, usize)> = self.book.nodes[n].children.iter().map(|(k, v)| (k, *v)).collect();
            ch.sort_by(|a, b| self.book.nodes[b.1].count.cmp(&self.book.nodes[a.1].count).then(a.0.cmp(b.0)));
            for (san, c) in ch.into_iter().take(40) {
                let pct = self.book.nodes[c].count as f64 / total * 100.0;
                let mut r = row(self.exp_moves.len() as i32, 0, san, &self.book.nodes[c].name, &format!("{:.1}%", pct));
                r.bar = (pct / 100.0) as f32;
                rows.push(r);
                self.exp_moves.push(san.clone());
            }
        }
        if rows.is_empty() {
            ui.set_exp_line(format!("{}\n{}", ui.get_exp_line(), self.x("explorer-none")).into());
        }
        let (m, h) = finish_rows(rows);
        ui.set_exp_rows(m);
        ui.set_exp_h(h);
    }

    pub fn exp_click(&mut self, i: usize) {
        if let Some(san) = self.exp_moves.get(i).cloned() {
            self.play_san(&san);
        }
    }

    fn fill_traps(&mut self, ui: &MainWindow) {
        let q = ui.get_t_trap().to_string().to_lowercase();
        let side = ["all", "white", "black"][self.trap_side];
        ui.set_trap_side(self.x(["side-all", "side-white", "side-black"][self.trap_side]).into());
        self.trap_items.clear();
        let mut rows = vec![];
        for (i, t) in crate::data::TRAPS.iter().enumerate() {
            if !q.is_empty() && !t.name.to_lowercase().contains(&q) && !t.moves.to_lowercase().contains(&q) {
                continue;
            }
            if side != "all" && t.side.to_lowercase() != side {
                continue;
            }
            let title = if t.variant.is_empty() { t.name.clone() } else { format!("{} — {}", t.name, t.variant) };
            rows.push(row(self.trap_items.len() as i32, 0, &title, &t.moves, &t.side));
            self.trap_items.push(i);
            if rows.len() >= 60 {
                break;
            }
        }
        let (m, h) = finish_rows(rows);
        ui.set_trap_rows(m);
        ui.set_trap_h(h);
    }

    pub fn trap_click(&mut self, i: usize) {
        if let Some(&ti) = self.trap_items.get(i) {
            let mv = crate::data::TRAPS[ti].moves.clone();
            self.load_san_line(&mv);
        }
    }

    // ------------------------------------------------------------ editor
    pub fn ed_from_board(&mut self) {
        self.ed.grid = self.game.board();
        let fen = self.game.fen();
        let f: Vec<&str> = fen.split(' ').collect();
        self.ed.white = f.get(1) == Some(&"w");
        let c = f.get(2).copied().unwrap_or("-");
        self.ed.castle = [c.contains('K'), c.contains('Q'), c.contains('k'), c.contains('q')];
        self.ed.msg = self.x("ed-hint").to_string();
    }

    pub fn ed_fen(&self) -> String {
        let pc = ['P', 'N', 'B', 'R', 'Q', 'K', 'p', 'n', 'b', 'r', 'q', 'k'];
        let mut rows = vec![];
        for rank in (0..8).rev() {
            let mut s = String::new();
            let mut empty = 0;
            for file in 0..8 {
                let p = self.ed.grid[rank * 8 + file];
                if p < 0 {
                    empty += 1;
                } else {
                    if empty > 0 {
                        s += &empty.to_string();
                        empty = 0;
                    }
                    s.push(pc[p as usize]);
                }
            }
            if empty > 0 {
                s += &empty.to_string();
            }
            rows.push(s);
        }
        let g = &self.ed.grid;
        let mut c = String::new();
        if self.ed.castle[0] && g[4] == 5 && g[7] == 3 { c.push('K'); }
        if self.ed.castle[1] && g[4] == 5 && g[0] == 3 { c.push('Q'); }
        if self.ed.castle[2] && g[60] == 11 && g[63] == 9 { c.push('k'); }
        if self.ed.castle[3] && g[60] == 11 && g[56] == 9 { c.push('q'); }
        if c.is_empty() {
            c.push('-');
        }
        format!("{} {} {} - 0 1", rows.join("/"), if self.ed.white { "w" } else { "b" }, c)
    }

    pub fn ed_apply(&mut self) {
        let fen = self.ed_fen();
        match Game::from_fen(&fen) {
            Ok(g) => {
                self.new_game_state(g);
                self.mode = Mode::Free;
                self.flipped = false;
                self.tab = 11;
                let m = self.x("ed-ok");
                self.toast(m);
                self.restart_search();
                self.refresh();
            }
            Err(_) => {
                self.ed.msg = self.x("ed-bad").to_string();
                self.refresh();
            }
        }
    }

    fn fill_editor(&mut self, ui: &MainWindow) {
        ui.set_ed_tool(self.ed.tool);
        ui.set_ed_white(self.ed.white);
        ui.set_ed_k(self.ed.castle[0]);
        ui.set_ed_q(self.ed.castle[1]);
        ui.set_ed_bk(self.ed.castle[2]);
        ui.set_ed_bq(self.ed.castle[3]);
        ui.set_ed_msg(self.ed.msg.clone().into());
    }

    // ---------------------------------------------------------- settings
    fn fill_settings(&mut self, ui: &MainWindow) {
        ui.set_st_depth(self.st.depth.to_string().into());
        ui.set_st_lines(self.st.multipv.to_string().into());
        ui.set_st_threads(if self.st.threads == 0 { "auto".to_string() } else { self.st.threads.to_string() }.into());
        ui.set_st_hash(if self.st.hash == 0 { "auto".to_string() } else { self.st.hash.to_string() }.into());
        let nm = |l: &[crate::packs::PackInfo], id: &str| l.iter().find(|p| p.id == id).map(|p| p.name.clone()).unwrap_or_else(|| id.to_string());
        ui.set_piece_pack(nm(&self.pk_pieces, &self.st.piece_pack).into());
        ui.set_sound_pack(nm(&self.pk_sounds, &self.st.sound_pack).into());
        ui.set_board_pack(nm(&self.pk_boards, &self.st.board_pack).into());
        ui.set_device_text(self.device_text.clone().into());
        ui.set_anim_pack(self.cur_anim().name.into());
        ui.set_st_volume(format!("{}%", self.st.volume).into());
        ui.set_dl_text(self.dl_text.clone().into());
        let cur = if self.st.engine_path.is_empty() { String::new() } else { self.st.engine_path.clone() };
        let mut rows = vec![];
        for (i, p) in engine::find_engines().iter().enumerate() {
            let mut name = std::path::Path::new(p).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            if std::path::Path::new(p) == crate::fairy::path() {
                name = "Fairy-Stockfish".to_string();
            }
            let mut r = row(i as i32, 2, &name, "", if *p == cur || (cur.is_empty() && i == 0) { "●" } else { "" });
            r.tone = 1;
            rows.push(r);
        }
        let (m, h) = finish_rows(rows);
        ui.set_engine_rows(m);
        ui.set_engine_h(h);
    }

    pub fn step_depth(&mut self, d: i32) { self.st.depth = (self.st.depth + d).clamp(6, 60); self.after_setting(); }
    pub fn step_lines(&mut self, d: i32) { self.st.multipv = (self.st.multipv + d).clamp(1, 6); self.after_setting(); }
    pub fn step_threads(&mut self, d: i32) { self.st.threads = (self.st.threads + d).clamp(0, self.sys.cpus.max(1)); self.after_setting(); }
    pub fn step_hash(&mut self, d: i32) {
        let opts: Vec<i32> = HASHES.iter().copied().filter(|h| *h <= self.sys.max_hash.max(16)).collect();
        let i = opts.iter().position(|h| *h == self.st.hash).unwrap_or(4) as i32;
        self.st.hash = opts[((i + d).clamp(0, opts.len() as i32 - 1)) as usize];
        self.after_setting();
    }

    fn after_setting(&mut self) {
        self.save_settings();
        self.lines.clear();
        self.restart_search();
        self.refresh();
    }

    pub fn engine_pick(&mut self, i: usize) {
        let list = engine::find_engines();
        if let Some(p) = list.get(i).cloned() {
            self.st.engine_path = p.clone();
            self.save_settings();
            self.cancel.store(true, Ordering::Relaxed);
            self.engine_name.clear();
            self.engine_failed = false;
            std::thread::spawn(move || {
                let r = engine().load(&p);
                let _ = slint::invoke_from_event_loop(move || {
                    with_app(|a| {
                        match r {
                            Ok(st) => a.engine_name = st.name,
                            Err(e) => {
                                logf(&format!("engine load: {}", e.message()));
                                a.engine_failed = true;
                            }
                        }
                        a.lines.clear();
                        a.restart_search();
                        a.refresh();
                    });
                });
            });
            self.refresh();
        }
    }

    pub fn test_device(&mut self) {
        self.device_text = self.x("device-testing").to_string();
        self.refresh();
        let (cpus, ram) = (self.sys.cpus, self.sys.ram_mb);
        self.cancel.store(true, Ordering::Relaxed);
        std::thread::spawn(move || {
            let r = engine().bench(1500, cpus.min(4));
            let _ = slint::invoke_from_event_loop(move || {
                with_app(|a| {
                    match r {
                        Ok(v) => {
                            let nps = v.get("nps").and_then(|x| x.as_u64()).unwrap_or(0);
                            let bt = v.get("threads").and_then(|x| x.as_i64()).unwrap_or(1) as i32;
                            let tier = engine::device_tier(cpus, ram, nps, bt);
                            a.st.tier = tier.to_string();
                            a.save_settings();
                            a.device_text = format!("{} CPU · {} MB · {:.1} Mn/s → {}", cpus, ram, nps as f64 / 1e6, tier);
                        }
                        Err(_) => a.device_text = a.x("device-fail").to_string(),
                    }
                    a.restart_search();
                    a.refresh();
                });
            });
        });
    }
}
