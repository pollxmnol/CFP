// Application state and the core behaviour: board, engine jobs, packs, settings.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::Value;
use shakmaty::{Color, Role};
use slint::{ComponentHandle, Image, ModelRc, SharedString, VecModel};

use crate::engine::{engine, Info, SearchOpts};
use crate::game::*;
use crate::i18n::{self, s, t, Lang};
use crate::review::{self, Ctx, Ev, Graded, Grade, LineEv, Term};
use crate::tabs::MoveSnap;
use crate::{packs, perf, platform, user_dir, logf, Cell, Line, MainWindow, MoveRow, Row, Arrow, Tr, BotItem};

// ------------------------------------------------------------------ bots
#[derive(Clone)]
pub struct Bot {
    pub name: String,
    pub level: i32,
    pub style: String,
    pub elo: i32,
    pub path: PathBuf,
}

fn cap(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

pub fn parse_bot(file: &str, path: PathBuf) -> Bot {
    let id = file.rsplit_once('.').map(|x| x.0).unwrap_or(file);
    let mut tk: Vec<&str> = id.split('-').filter(|x| !x.is_empty()).collect();
    if tk.first() == Some(&"bot") {
        tk.remove(0);
    }
    let mut level = 5;
    let mut style = String::from("neutral");
    if let Some(n) = tk.first().and_then(|x| x.parse::<i32>().ok()) {
        level = n;
        tk.remove(0);
    }
    if matches!(tk.first(), Some(&"agg") | Some(&"def")) {
        style = tk.remove(0).to_string();
    }
    if tk.len() >= 2 && tk.last().map(|c| c.len() == 2).unwrap_or(false) {
        tk.pop();
    }
    let name = if tk.is_empty() { "Bot".to_string() } else { tk.iter().map(|x| cap(x)).collect::<Vec<_>>().join(" ") };
    Bot { name, level, style, elo: 1320 + (level.min(10) - 1) * 165, path }
}

pub fn load_bots(root: &str) -> Vec<Bot> {
    let mut v = vec![];
    if let Ok(rd) = std::fs::read_dir(format!("{}/Bots", root)) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let ext = name.rsplit('.').next().unwrap_or("").to_lowercase();
            if matches!(ext.as_str(), "svg" | "png" | "jpg" | "jpeg" | "webp") {
                v.push(parse_bot(&name, e.path()));
            }
        }
    }
    v.sort_by(|a, b| (a.level, &a.style, &a.name).cmp(&(b.level, &b.style, &b.name)));
    v
}

// -------------------------------------------------------------- settings
#[derive(serde::Serialize, serde::Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    pub lang: String,
    pub analysis: bool,
    pub sound: bool,
    pub arrows: bool,
    pub icons: bool,
    pub mode: String,
    pub depth: i32,
    pub multipv: i32,
    pub threads: i32,
    pub hash: i32,
    pub syzygy: String,
    pub tier: String,
    pub engine_path: String,
    pub piece_pack: String,
    pub sound_pack: String,
    pub board_pack: String,
    pub cc_user: String,
    pub cc_kind: i32,
    pub anim: String,
    pub mate_fx: String,
    pub volume: i32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            lang: "ar".into(), analysis: true, sound: true, arrows: true, icons: true, mode: "auto".into(),
            depth: 22, multipv: 3, threads: 0, hash: 128, syzygy: String::new(), tier: String::new(),
            engine_path: String::new(), piece_pack: "default".into(), sound_pack: "default".into(),
            board_pack: "default".into(), cc_user: String::new(), cc_kind: 0,
            anim: "default".into(), mate_fx: "video".into(), volume: 100,
        }
    }
}

fn settings_path() -> String {
    format!("{}/settings.json", user_dir())
}

pub fn load_settings() -> Settings {
    std::fs::read_to_string(settings_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

// ------------------------------------------------------------ eval cache
pub static EVALS: std::sync::LazyLock<Mutex<HashMap<String, Ev>>> = std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

pub fn ev_key(fen: &str) -> String {
    fen.split(' ').take(4).collect::<Vec<_>>().join(" ")
}

pub fn ev_from_infos(fen: &str, infos: &[Info]) -> Option<Ev> {
    let lines: Vec<LineEv> = infos.iter().filter(|i| !i.pv.is_empty()).map(|i| LineEv { cp: i.cp, mate: i.mate, pv: i.pv.clone() }).collect();
    if lines.is_empty() {
        return None;
    }
    Some(Ev {
        white_to_move: fen.split(' ').nth(1) == Some("w"),
        depth: infos.iter().map(|i| i.depth).max().unwrap_or(0),
        lines,
        terminal: None,
        cap_ms: 0,
    })
}

pub fn put_ev(fen: &str, ev: Ev) {
    let k = ev_key(fen);
    let mut m = EVALS.lock();
    match m.get(&k) {
        Some(old) if old.depth > ev.depth && old.terminal.is_none() => {}
        _ => {
            m.insert(k, ev);
        }
    }
}

pub fn get_ev(fen: &str) -> Option<Ev> {
    EVALS.lock().get(&ev_key(fen)).cloned()
}

// ----------------------------------------------------------- opening book
pub struct BNode {
    pub count: i64,
    pub children: HashMap<String, usize>,
    pub name: String,
}

pub struct Book {
    pub nodes: Vec<BNode>,
}

impl Book {
    pub fn build() -> Book {
        let mut b = Book { nodes: vec![BNode { count: 0, children: HashMap::new(), name: String::new() }] };
        for o in crate::data::OPENINGS.iter() {
            let w = (o.count as i64).max(1);
            let mut n = 0usize;
            b.nodes[0].count += w;
            for tok in o.moves.split_whitespace() {
                let next = match b.nodes[n].children.get(tok) {
                    Some(&c) => c,
                    None => {
                        let id = b.nodes.len();
                        b.nodes.push(BNode { count: 0, children: HashMap::new(), name: o.name.clone() });
                        b.nodes[n].children.insert(tok.to_string(), id);
                        id
                    }
                };
                n = next;
                b.nodes[n].count += w;
            }
        }
        b
    }
    pub fn node_for(&self, sans: &[String]) -> Option<usize> {
        let mut n = 0usize;
        for s in sans {
            n = *self.nodes[n].children.get(s)?;
        }
        Some(n)
    }
}

// ------------------------------------------------------------------- app
#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Free,
    Bot(usize, Color),
}

pub struct ChessCom {
    pub user: String,
    pub class_i: usize,
    pub result_i: usize,
    pub games: Vec<Value>,
    pub offset: usize,
    pub has_more: bool,
    pub status: String,
    pub card: String,
    pub watching: bool,
    pub speed_i: usize,
    pub timer: slint::Timer,
    pub busy: bool,
}

pub struct Live {
    pub watching: bool,
    pub auto: bool,
    pub stop: Arc<AtomicBool>,
    pub seen: HashSet<String>,
    pub first: bool,
    pub games: Vec<Value>,
    pub card: String,
}

pub struct Editor {
    pub grid: [i8; 64],
    pub tool: i32,
    pub white: bool,
    pub castle: [bool; 4],
    pub msg: String,
}

pub struct App {
    pub ui: slint::Weak<MainWindow>,
    pub root: String,
    pub game: Game,
    pub mode: Mode,
    pub flipped: bool,
    pub selected: Option<u8>,
    pub drag_from: Option<u8>,
    pub promo: Option<(u8, u8)>,
    pub bots: Vec<Bot>,
    pub bot_images: Vec<Image>,
    pub piece_imgs: Vec<Image>,
    pub icon_imgs: Vec<Image>,
    pub lang: Lang,
    pub st: Settings,
    pub sys: perf::Sys,
    pub lines: Vec<Info>,
    pub lines_fen: String,
    pub cancel: Arc<AtomicBool>,
    pub gen: u64,
    pub thinking: bool,
    pub toast_timer: slint::Timer,
    pub openings: HashMap<String, String>,
    pub book: Book,
    pub engine_present: bool,
    pub engine_name: String,
    pub engine_failed: bool,
    pub tab: i32,
    pub pk_pieces: Vec<packs::PackInfo>,
    pub pk_sounds: Vec<packs::PackInfo>,
    pub pk_boards: Vec<packs::PackInfo>,
    // review
    pub grades: Vec<Option<Graded>>,
    pub grades_sig: String,
    pub review_busy: bool,
    pub review_cancel: Arc<AtomicBool>,
    pub review_kind: u8,
    pub has_report: bool,
    pub rep_open: HashSet<usize>,
    // lists
    pub open_side: usize,
    pub trap_side: usize,
    pub open_items: Vec<usize>,
    pub trap_items: Vec<usize>,
    pub exp_moves: Vec<String>,
    pub arch_players: Vec<String>,
    pub arch_player_i: usize,
    pub arch_items: Vec<Value>,
    pub cc: ChessCom,
    pub live: Live,
    pub cc_current: Option<Value>,
    pub ed: Editor,
    pub device_text: String,
    pub game_id: u64,
    pub live_grades: HashMap<String, Graded>,
    pub keys: Vec<String>,
    pub keys_sig: String,
    // Retained for compatibility with App initialization in main.rs.
    // refresh() deliberately does not reuse this value across positions.
    #[allow(dead_code)]
pub last_bar: (f32, String),
    pub rep_filter: Option<usize>,
    pub anims: Vec<crate::anims::Anim>,
    pub anim_active: Option<crate::anims::ActiveAnim>,
    pub anim_timer: slint::Timer,
    pub suppress_anim: bool,
    pub clock: Option<crate::clock::Clock>,
    pub auto_flip: bool,
    pub dl_text: String,
    pub dl_busy: bool,
    pub end_phase: u8,
    pub fx_timer: slint::Timer,
}

thread_local! {
    pub static APP: std::cell::RefCell<Option<App>> = const { std::cell::RefCell::new(None) };
}

pub fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|c| c.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

pub fn fen_key(fen: &str) -> String {
    fen.split(' ').take(2).collect::<Vec<_>>().join(" ")
}

pub fn col(rgb: u32) -> slint::Color {
    slint::Color::from_rgb_u8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub fn hex_col(h: &str) -> slint::Color {
    let v = u32::from_str_radix(h.trim_start_matches('#'), 16).unwrap_or(0x808080);
    col(v)
}

fn fmt_cp(cp: i32) -> String {
    format!("{:+.2}", cp as f32 / 100.0)
}

/// (text, white's share of the bar 0..1, tone) from a side-to-move score.
pub fn fmt_bar(cp: Option<i32>, mate: Option<i32>, white_to_move: bool) -> (String, f32, i32) {
    let sign = if white_to_move { 1 } else { -1 };
    if let Some(m) = mate {
        let m = m * sign;
        let txt = if m > 0 { format!("M{}", m) } else { format!("-M{}", -m) };
        return (txt, if m > 0 { 1.0 } else { 0.0 }, if m > 0 { 1 } else { -1 });
    }
    let cp = cp.unwrap_or(0) * sign;
    let frac = 1.0 / (1.0 + (-(cp as f32) / 400.0).exp());
    let tone = if cp > 40 { 1 } else if cp < -40 { -1 } else { 0 };
    (fmt_cp(cp), frac, tone)
}

pub fn score_of(info: &Info, turn: Color) -> (String, f32, i32) {
    fmt_bar(info.cp, info.mate, turn == Color::White)
}

/// Bar value (fraction, label) for a position from the evaluation cache.
pub fn bar_from_cache(fen: &str) -> Option<(f32, String)> {
    let ev = get_ev(fen)?;
    match ev.terminal {
        Some(Term::Draw) => return Some((0.5, "½".into())),
        Some(Term::Mate) => {
            return Some(if ev.white_to_move { (0.0, "0-1".into()) } else { (1.0, "1-0".into()) });
        }
        None => {}
    }
    let l = ev.lines.first()?;
    let (txt, f, _) = fmt_bar(l.cp, l.mate, ev.white_to_move);
    let label = if l.mate.is_some() { txt } else { format!("{:+.1}", l.cp.unwrap_or(0) as f32 * if ev.white_to_move { 1.0 } else { -1.0 } / 100.0) };
    Some((f, label))
}

/// Analysis lines of an already evaluated position (shown until fresh ones arrive).
pub fn lines_from_cache(fen: &str) -> Vec<Info> {
    match get_ev(fen) {
        Some(ev) if ev.terminal.is_none() => ev
            .lines
            .iter()
            .enumerate()
            .map(|(i, l)| Info { depth: ev.depth, multipv: (i + 1) as _, cp: l.cp, mate: l.mate, pv: l.pv.clone(), ..Default::default() })
            .collect(),
        _ => vec![],
    }
}

pub fn satisfied(fen: &str, depth: i32, movetime: i32) -> bool {
    match get_ev(fen) {
        Some(e) => e.terminal.is_some() || e.depth >= depth || e.cap_ms >= movetime as i64,
        None => false,
    }
}

// --------------------------------------------------------- live grading
pub struct LiveTask {
    pub key: String,
    pub snap: MoveSnap,
    pub prev_loss: Option<f64>,
    pub prev: Option<(bool, u8)>,
    pub term_after: u8,
}

/// Evaluates both positions of a move (if not cached) and classifies it.
pub fn run_live_grade(t: &LiveTask, opts: &SearchOpts) -> Option<Graded> {
    let (b, a) = (&t.snap.before_fen, &t.snap.after_fen);
    if t.term_after != 0 {
        put_ev(a, Ev { white_to_move: a.split(' ').nth(1) == Some("w"), depth: 99, lines: vec![], terminal: Some(if t.term_after == 1 { Term::Mate } else { Term::Draw }), cap_ms: 0 });
    }
    let fens: Vec<&String> = if t.term_after != 0 { vec![b] } else { vec![b, a] };
    for f in fens {
        if satisfied(f, opts.depth, opts.movetime) {
            continue;
        }
        let mut lines: Vec<Info> = vec![];
        let r = engine().search(f, opts, Arc::new(AtomicBool::new(false)), |info| {
            let i = (info.multipv.max(1) - 1) as usize;
            if lines.len() <= i {
                lines.resize(i + 1, Info::default());
            }
            lines[i] = info.clone();
        });
        if r.is_err() {
            return None;
        }
        if let Some(mut ev) = ev_from_infos(f, &lines) {
            if ev.depth < opts.depth {
                ev.cap_ms = opts.movetime as i64;
            }
            put_ev(f, ev);
        }
    }
    let ev_b = get_ev(b);
    let ev_a = get_ev(a);
    review::classify(&Ctx {
        white: t.snap.white,
        uci: &t.snap.uci,
        before_fen: b,
        is_book: t.snap.is_book,
        legal_before: t.snap.legal_before,
        ev_b: ev_b.as_ref(),
        ev_a: ev_a.as_ref(),
        prev_loss: t.prev_loss,
        is_recapture: t.prev.map(|p| p.0 && t.snap.capture && p.1 == t.snap.to).unwrap_or(false),
    })
}

/// Row builder: assigns y / height to every row.
pub fn finish_rows(mut rows: Vec<Row>) -> (ModelRc<Row>, f32) {
    let mut y = 0.0f32;
    for r in rows.iter_mut() {
        r.y = y;
        y += r.h + 5.0;
    }
    (ModelRc::new(VecModel::from(rows)), y)
}

pub fn row(id: i32, kind: i32, title: &str, sub: &str, right: &str) -> Row {
    Row {
        id,
        y: 0.0,
        h: match kind {
            0 => 52.0,
            1 => 30.0,
            _ => 28.0,
        },
        kind,
        title: title.into(),
        sub: sub.into(),
        right: right.into(),
        tone: 0,
        bar: -1.0,
        btn1: SharedString::new(),
        btn2: SharedString::new(),
        col: slint::Color::from_argb_u8(0, 0, 0, 0),
        icon: Image::default(),
        has_icon: false,
    }
}

impl App {
    pub fn ui(&self) -> Option<MainWindow> {
        self.ui.upgrade()
    }

    pub fn tr(&self) -> &'static i18n::T {
        t(self.lang)
    }

    pub fn x(&self, key: &str) -> &'static str {
        s(self.lang, key)
    }

    pub fn v2sq(&self, v: usize) -> u8 {
        let (r, c) = (v / 8, v % 8);
        let (file, rank) = if self.flipped { (7 - c, r) } else { (c, 7 - r) };
        (rank * 8 + file) as u8
    }

    pub fn sq2v(&self, sq: u8) -> usize {
        let (file, rank) = ((sq % 8) as usize, (sq / 8) as usize);
        let (c, r) = if self.flipped { (7 - file, rank) } else { (file, 7 - rank) };
        r * 8 + c
    }

    pub fn targets(&self) -> Vec<u8> {
        match self.selected {
            Some(s) => self.game.legal().iter().filter(|m| m.0 == s).map(|m| m.1).collect(),
            None => vec![],
        }
    }

    pub fn human_color(&self) -> Option<Color> {
        match self.mode {
            Mode::Bot(_, h) => Some(h),
            Mode::Free => None,
        }
    }

    pub fn game_over_at_head(&self) -> bool {
        self.game.at_head() && self.game.end().is_some()
    }

    pub fn can_move(&self) -> bool {
        if self.game_over_at_head() || self.promo.is_some() || self.review_busy {
            return false;
        }
        match self.mode {
            Mode::Free => true,
            Mode::Bot(_, h) => self.game.at_head() && self.game.turn() == h,
        }
    }

    pub fn sig(&self) -> String {
        self.game.moves.iter().map(|m| m.uci.as_str()).collect::<Vec<_>>().join(" ") + "|" + &self.game.root_fen
    }

    pub fn ensure_keys(&mut self) {
        let sig = self.sig();
        if self.keys_sig != sig {
            self.keys = (0..self.game.moves.len()).map(|i| format!("{}|{}", ev_key(&self.game.fen_at(i)), self.game.moves[i].uci)).collect();
            self.keys_sig = sig;
        }
    }

    pub fn grade_at(&self, i: usize) -> Option<&Graded> {
        if self.grades_sig == self.sig() {
            if let Some(g) = self.grades.get(i).and_then(|g| g.as_ref()) {
                return Some(g);
            }
        }
        self.keys.get(i).and_then(|k| self.live_grades.get(k))
    }

    /// The displayed move still needs a grade: describe the work for the engine thread.
    pub fn live_task(&mut self) -> Option<LiveTask> {
        if !self.st.icons || !self.engine_present || self.engine_failed || self.review_busy {
            return None;
        }
        // A move may replace the abandoned continuation after navigating backward.
        // Rebuild position/move keys before checking whether the displayed move is graded.
        self.ensure_keys();
        let v = self.game.view;
        if v == 0 || v > self.game.moves.len() {
            return None;
        }
        let i = v - 1;
        if self.grade_at(i).is_some() {
            return None;
        }
        let m = &self.game.moves[i];
        let sans: Vec<String> = self.game.moves.iter().take(i + 1).map(|x| x.san.clone()).collect();
        let before = self.game.fen_at(i);
        let snap = MoveSnap {
            white: before.split(' ').nth(1) == Some("w"),
            uci: m.uci.clone(),
            after_fen: self.game.fen_at(i + 1),
            legal_before: self.game.legal_count_at(i),
            is_book: self.game.from_standard_start() && self.book.node_for(&sans).is_some(),
            capture: m.capture,
            to: m.to,
            before_fen: before,
        };
        Some(LiveTask {
            key: format!("{}|{}", ev_key(&snap.before_fen), snap.uci),
            snap,
            prev_loss: if i > 0 { Some(self.grade_at(i - 1).map(|g| g.loss).unwrap_or(0.0)) } else { None },
            prev: if i > 0 { Some((self.game.moves[i - 1].capture, self.game.moves[i - 1].to)) } else { None },
            term_after: self.game.terminal_at(i + 1),
        })
    }

    pub fn apply_live_grade(&mut self, key: String, g: Graded) {
        self.live_grades.insert(key, g);
        if !self.review_busy {
            self.refresh();
        }
    }

    pub fn profile(&self) -> perf::Params {
        perf::profile(&self.st.mode, &self.st.tier, self.st.depth, self.st.multipv, self.st.threads, self.st.hash, &self.sys)
    }

    pub fn mode_idx(&self) -> i32 {
        ["auto", "quick", "balanced", "deep", "custom"].iter().position(|m| *m == self.st.mode).unwrap_or(0) as i32
    }

    pub fn save_settings(&self) {
        if let Ok(j) = serde_json::to_string_pretty(&self.st) {
            let _ = std::fs::write(settings_path(), j);
        }
    }

    // ------------------------------------------------------ rendering
    pub fn refresh(&mut self) {
        self.ensure_keys();
        let ui = match self.ui() {
            Some(u) => u,
            None => return,
        };
        let tr = self.tr();
        let editing = self.tab == 9;
        let mut board = if editing { self.ed.grid } else { self.game.board() };
        if let Some(an) = &self.anim_active {
            for sq in &an.hide {
                board[*sq as usize] = -1;
            }
        }
        let targets = if editing { vec![] } else { self.targets() };
        let last = if editing { None } else { self.game.last_move() };
        let check = if editing { None } else { self.game.king_in_check() };
        let dragging = self.drag_from;

        let mut cells = Vec::with_capacity(64);
        let shown = if !editing && self.st.icons && self.game.view > 0 { self.grade_at(self.game.view - 1).map(|g| g.grade) } else { None };
        // these grades keep the normal last-move colour
        let special = shown.filter(|g| !matches!(g, Grade::Best | Grade::Excellent | Grade::Good | Grade::Inaccuracy | Grade::Book | Grade::Mistake | Grade::Forced));
        let tint = special.map(|g| {
            let c = g.color();
            slint::Color::from_argb_u8(150, (c >> 16) as u8, (c >> 8) as u8, c as u8)
        });
        ui.set_move_fx_on(special.is_some());
        if let Some(g) = special {
            ui.set_move_fx_kind(Grade::ORDER.iter().position(|x| *x == g).unwrap_or(0) as i32);
            ui.set_move_fx_seq((self.game_id as i32).wrapping_mul(1000).wrapping_add(self.game.view as i32));
            ui.set_move_fx_tone(tint.unwrap_or_default().with_alpha(1.0));
        }
        ui.set_mate_video(self.st.mate_fx != "classic");
        ui.set_mate_fx_label(self.x("mate-fx").into());
        ui.set_mate_fx_name(if self.st.mate_fx == "classic" { self.x("fx-classic") } else { "Chess.com" }.into());
        for v in 0..64usize {
            let sq = self.v2sq(v);
            let (file, rank) = (sq % 8, sq / 8);
            let is_target = targets.contains(&sq);
            cells.push(Cell {
                piece: board[sq as usize] as i32,
                light: (file + rank) % 2 == 1,
                selected: self.selected == Some(sq),
                last: last.map(|l| l.0 == sq || l.1 == sq).unwrap_or(false),
                target: is_target,
                capture: is_target && board[sq as usize] >= 0,
                check: check == Some(sq),
                ghost: dragging == Some(sq),
                tinted: tint.is_some(),
                tint: tint.unwrap_or_default(),
                file_label: if v / 8 == 7 { SharedString::from(((b'a' + file) as char).to_string()) } else { SharedString::new() },
                rank_label: if v % 8 == 0 { SharedString::from((rank + 1).to_string()) } else { SharedString::new() },
            });
        }
        ui.set_cells(ModelRc::new(VecModel::from(cells)));
        ui.set_flipped(self.flipped);
        ui.set_current_ply(self.game.view as i32);
        ui.set_tab(self.tab);

        // move list (with grade dots)
        let root_pos = parse_fen(&self.game.root_fen).ok();
        let root_white = root_pos.as_ref().map(|p| shakmaty::Position::turn(p) == Color::White).unwrap_or(true);
        let mut no = root_pos.as_ref().map(|p| shakmaty::Position::fullmoves(p).get()).unwrap_or(1);
        let clear = slint::Color::from_argb_u8(0, 0, 0, 0);
        let dot = |i: usize| -> slint::Color {
            match self.grade_at(i) {
                Some(g) if self.st.icons => col(g.grade.color()),
                _ => clear,
            }
        };
        let mut rows: Vec<MoveRow> = vec![];
        let mut i = 0usize;
        let n = self.game.moves.len();
        if !root_white && n > 0 {
            rows.push(MoveRow { num: format!("{}.", no).into(), w: "…".into(), b: self.game.moves[0].san.clone().into(), wi: -1, bi: 1, wcol: clear, bcol: dot(0) });
            i = 1;
            no += 1;
        }
        while i < n {
            let b = self.game.moves.get(i + 1);
            rows.push(MoveRow {
                num: format!("{}.", no).into(),
                w: self.game.moves[i].san.clone().into(),
                b: b.map(|m| m.san.clone()).unwrap_or_default().into(),
                wi: (i + 1) as i32,
                bi: if b.is_some() { (i + 2) as i32 } else { -1 },
                wcol: dot(i),
                bcol: if b.is_some() { dot(i + 1) } else { clear },
            });
            i += 2;
            no += 1;
        }
        let view = self.game.view as i32;
        let cur_row = if view == 0 { 0 } else { rows.iter().position(|r| r.wi == view || r.bi == view).unwrap_or(0) };
        ui.set_rows(ModelRc::new(VecModel::from(rows)));
        ui.set_scroll_y(-((cur_row.saturating_sub(1)) as f32 * 26.0));

        // grade badge on the board
        let mut badge = false;
        if self.st.icons && self.game.view > 0 {
            if let Some(g) = self.grade_at(self.game.view - 1) {
                if let Some(ic) = self.icon_imgs.get(Grade::ORDER.iter().position(|x| *x == g.grade).unwrap_or(0)) {
                    ui.set_badge_icon(ic.clone());
                    let m = &self.game.moves[self.game.view - 1];
                    ui.set_badge_cell(self.sq2v(m.to) as i32);
                    badge = true;
                }
            }
        }
        ui.set_badge_on(badge);

        // player bars
        let (top_c, bot_c) = if self.flipped { (Color::White, Color::Black) } else { (Color::Black, Color::White) };
        let turn = self.game.turn();
        let live = self.game.end().is_none();
        let bar = |c: Color| -> (String, String, Option<Image>) {
            let side = if c == Color::White { tr.white } else { tr.black };
            match self.mode {
                Mode::Bot(bi, h) => {
                    if c == h {
                        (tr.you.to_string(), side.to_string(), None)
                    } else {
                        let b = &self.bots[bi];
                        (b.name.clone(), format!("ELO {}  ·  {}", b.elo, side), self.bot_images.get(bi).cloned())
                    }
                }
                Mode::Free => (side.to_string(), String::new(), None),
            }
        };
        let (tt, ts, ti) = bar(top_c);
        let (bt, bs, bi) = bar(bot_c);
        ui.set_top_title(tt.into());
        ui.set_top_sub(ts.into());
        ui.set_top_has_image(ti.is_some());
        if let Some(i) = ti {
            ui.set_top_image(i);
        }
        ui.set_top_active(live && turn == top_c);
        ui.set_bottom_title(bt.into());
        ui.set_bottom_sub(bs.into());
        ui.set_bottom_has_image(bi.is_some());
        if let Some(i) = bi {
            ui.set_bottom_image(i);
        }
        ui.set_bottom_active(live && turn == bot_c);

        // king effects at the end of a game
        let mut fx = (-1i32, 0i32, String::new(), 5i32, -1i32, 1i32, String::new(), 11i32);
        if self.tab != 9 && self.game.at_head() {
            if let Some(end) = self.game.end() {
                let sq_cell = |c: Color| self.game.king_sq(c).map(|s| self.sq2v(s) as i32).unwrap_or(-1);
                let pc = |c: Color| if c == Color::White { 5 } else { 11 };
                match end {
                    End::Checkmate(w) | End::Resign(w) | End::Timeout(w) => {
                        let l = !w;
                        let lose_kind = if matches!(end, End::Checkmate(_)) { 1 } else { 2 };
                        let lose_txt = match end {
                            End::Checkmate(_) => self.x("fx-mate"),
                            End::Timeout(_) => self.x("fx-time"),
                            _ => self.x("fx-resign"),
                        };
                        fx = (sq_cell(w), 0, self.x("fx-winner").to_string(), pc(w), sq_cell(l), lose_kind, lose_txt.to_string(), pc(l));
                    }
                    _ => {
                        let d = self.x("fx-draw").to_string();
                        fx = (sq_cell(Color::White), 3, d.clone(), 5, sq_cell(Color::Black), 3, d, 11);
                    }
                }
            }
        }
        ui.set_fx_phase(if fx.0 >= 0 { self.end_phase as i32 } else { 0 });
        ui.set_fx1_cell(fx.0);
        ui.set_fx1_kind(fx.1);
        ui.set_fx1_text(fx.2.into());
        ui.set_fx1_piece(fx.3);
        ui.set_fx2_cell(fx.4);
        ui.set_fx2_kind(fx.5);
        ui.set_fx2_text(fx.6.into());
        ui.set_fx2_piece(fx.7);

        let (banner, tone) = self.banner();
        ui.set_banner_text(banner.into());
        ui.set_banner_tone(tone);

        let status = if self.review_busy {
            self.x("review-busy")
        } else if !live {
            ""
        } else if self.thinking {
            tr.thinking
        } else {
            match self.mode {
                Mode::Bot(..) => {
                    if self.can_move() { tr.your_turn } else { "" }
                }
                Mode::Free => {
                    if turn == Color::White { tr.white_to_move } else { tr.black_to_move }
                }
            }
        };
        ui.set_status_text(status.into());
        ui.set_thinking(self.thinking || self.review_busy);

        let plies = self.game.moves.len();
        ui.set_can_undo(plies > 0 && self.game.at_head() && !self.review_busy && self.clock.is_none());
        self.set_clock_labels(&ui);
        ui.set_can_resign(live && plies > 0 && self.game.at_head());
        ui.set_analysis_on(self.st.analysis);
        ui.set_arrows_on(self.st.arrows);
        ui.set_icons_on(self.st.icons);
        ui.set_mode_idx(self.mode_idx());
        ui.set_sound_on(platform::SOUND_ON.load(Ordering::Relaxed));
        ui.set_lang_name(self.lang.label().into());

        let name = self.openings.get(&fen_key(&self.game.fen())).cloned().unwrap_or_default();
        ui.set_opening_text(name.into());

        // analysis lines, eval bar, arrows
        let cur_fen = self.game.fen();
        let prof = self.profile();
        let mut ui_lines = vec![];
        let mut arrows: Vec<Arrow> = vec![];
        let disp: Vec<Info> = if self.lines_fen == cur_fen && !self.lines.is_empty() { self.lines.clone() } else { lines_from_cache(&cur_fen) };
        // Never carry an evaluation over from a different position.
        // A cached or live score for the current FEN will replace this neutral state below.
        let (mut frac, mut etext) = (0.5, "—".to_string());
        let mut have_bar = false;
        let mut info_txt = String::new();
        match self.game.terminal_at(self.game.view) {
            1 => {
                // terminal_at() returns 1 for checkmate; the side to move is the loser.
                let winner = match self.game.turn() {
                    Color::White => Color::Black,
                    Color::Black => Color::White,
                };
                frac = if winner == Color::White { 1.0 } else { 0.0 };
                etext = if winner == Color::White { "1-0".into() } else { "0-1".into() };
                have_bar = true;
            }
            2 => {
                // Stalemate or insufficient material is a draw.
                frac = 0.5;
                etext = "½".into();
                have_bar = true;
            }
            _ if !disp.is_empty() => {
            let turn = self.game.turn();
            for (i, info) in disp.iter().enumerate() {
                if info.pv.is_empty() {
                    continue;
                }
                let (txt, f, tone) = score_of(info, turn);
                if i == 0 {
                    have_bar = true;
                    frac = f;
                    etext = if info.mate.is_some() { txt.clone() } else { format!("{:+.1}", info.cp.unwrap_or(0) as f32 * if turn == Color::White { 1.0 } else { -1.0 } / 100.0) };
                    info_txt = format!("depth {}", info.depth);
                    if info.nps > 0 {
                        info_txt += &format!("  ·  {:.1} Mn/s", info.nps as f64 / 1e6);
                    }
                    if let Some(w) = &info.wdl {
                        if w.len() == 3 {
                            let (a, d, b) = if turn == Color::White { (w[0], w[1], w[2]) } else { (w[2], w[1], w[0]) };
                            info_txt += &format!("  ·  W {:.0}%  D {:.0}%  L {:.0}%", a as f32 / 10.0, d as f32 / 10.0, b as f32 / 10.0);
                        }
                    }
                }
                if ui_lines.len() < prof.show.max(1) {
                    let san = pv_to_san(&cur_fen, &info.pv, 9).join(" ");
                    ui_lines.push(Line { score: txt.into(), pv: san.into(), tone });
                    if self.st.arrows && self.st.analysis && self.tab != 9 && !self.game_over_at_head() {
                        if let Some(a) = arrow_path(self, &info.pv[0], i) {
                            arrows.push(a);
                        }
                    }
                }
            }
            }
            _ => {}
        }
        if !have_bar {
            if let Some((f, t)) = bar_from_cache(&cur_fen) {
                frac = f;
                etext = t;
            }
        }
        // purple arrow on the displayed move when it is tricky
        let v = self.game.view;
        if self.st.arrows && self.tab != 9 && v > 0 && self.grade_at(v - 1).map(|g| g.grade == review::Grade::Tricky).unwrap_or(false) {
            if let Some(a) = arrow_path(self, &self.game.moves[v - 1].uci, TRICKY_ARROW) {
                arrows.push(a);
            }
        }
        ui.set_lines(ModelRc::new(VecModel::from(ui_lines)));
        ui.set_arrows(ModelRc::new(VecModel::from(arrows)));
        ui.set_eval_frac(frac);
        ui.set_eval_text(etext.into());
        ui.set_ana_info(info_txt.into());

        let (etxt, ok) = if !self.engine_present {
            (tr.no_engine.to_string(), false)
        } else if self.engine_failed {
            (tr.engine_failed.to_string(), false)
        } else if self.engine_name.is_empty() {
            (tr.engine_starting.to_string(), true)
        } else {
            (format!("{}: {}", tr.engine, self.engine_name), true)
        };
        ui.set_engine_text(etxt.into());
        ui.set_engine_ok(ok);
        self.refresh_tabs(&ui);
    }

    pub fn banner(&self) -> (String, i32) {
        let tr = self.tr();
        let end = match self.game.end() {
            Some(e) if self.game.at_head() => e,
            _ => return (String::new(), 0),
        };
        let win_tone = |winner: Color| -> i32 {
            match self.human_color() {
                Some(h) => {
                    if h == winner { 1 } else { -1 }
                }
                None => 0,
            }
        };
        match end {
            End::Checkmate(w) => ((if w == Color::White { tr.mate_white } else { tr.mate_black }).to_string(), win_tone(w)),
            End::Resign(w) => ((if w == Color::White { tr.resigned_white } else { tr.resigned_black }).to_string(), win_tone(w)),
            End::Timeout(w) => ((if w == Color::White { self.x("time-white-wins") } else { self.x("time-black-wins") }).to_string(), win_tone(w)),
            End::Stalemate => (tr.stalemate.to_string(), 0),
            End::Insufficient => (tr.insufficient.to_string(), 0),
            End::SeventyFiveMove => (tr.fifty.to_string(), 0),
            End::Fivefold => (tr.repetition.to_string(), 0),
        }
    }

    pub fn apply_lang(&mut self) {
        let ui = match self.ui() {
            Some(u) => u,
            None => return,
        };
        let tr = self.tr();
        let l = self.lang;
        let g = ui.global::<Tr>();
        g.set_rtl(l == Lang::Ar);
        g.set_new_game(tr.new_game.into());
        g.set_flip(tr.flip.into());
        g.set_undo(tr.undo.into());
        g.set_resign(tr.resign.into());
        g.set_analysis(tr.analysis.into());
        g.set_moves(tr.moves.into());
        g.set_copy_fen(tr.copy_fen.into());
        g.set_paste(tr.paste.into());
        g.set_load_pgn(tr.load_pgn.into());
        g.set_save_pgn(tr.save_pgn.into());
        g.set_choose_opponent(tr.choose_opponent.into());
        g.set_your_side(tr.your_side.into());
        g.set_white(tr.white.into());
        g.set_black(tr.black.into());
        g.set_random(tr.random.into());
        g.set_start(tr.start.into());
        g.set_free_play(tr.free_play.into());
        g.set_cancel(tr.cancel.into());
        g.set_no_lines(tr.no_lines.into());
        macro_rules! set { ($f:ident, $k:expr) => { g.$f(s(l, $k).into()); }; }
        set!(set_t_play, "t-play"); set!(set_t_analysis, "t-analysis"); set!(set_t_review, "t-review");
        set!(set_t_archive, "t-archive"); set!(set_t_chesscom, "t-chesscom"); set!(set_t_live, "t-live");
        set!(set_t_openings, "t-openings"); set!(set_t_explorer, "t-explorer"); set!(set_t_traps, "t-traps");
        set!(set_t_editor, "t-editor"); set!(set_t_settings, "t-settings");
        set!(set_quick_review, "quick-review"); set!(set_deep_review, "deep-review"); set!(set_stop, "stop");
        set!(set_search, "search"); set!(set_more, "more"); set!(set_watch, "watch"); set!(set_review, "review");
        set!(set_open, "open"); set!(set_delete, "delete"); set!(set_apply, "apply"); set!(set_clear, "clear");
        set!(set_start_pos, "start-pos"); set!(set_from_board, "from-board"); set!(set_erase, "erase");
        set!(set_to_move, "to-move"); set!(set_castling, "castling"); set!(set_arrows, "arrows");
        set!(set_icons, "icons"); set!(set_sound, "sound"); set!(set_language, "language");
        set!(set_perf_mode, "perf-mode"); set!(set_engine_s, "engine-s"); set!(set_syzygy, "syzygy");
        set!(set_pieces_s, "pieces-s"); set!(set_sounds_s, "sounds-s"); set!(set_boards_s, "boards-s");
        set!(set_speed_test, "speed-test"); set!(set_depth_s, "depth-s"); set!(set_lines_s, "lines-s");
        set!(set_threads_s, "threads-s"); set!(set_hash_s, "hash-s"); set!(set_auto_review, "auto-review");
        set!(set_accuracy, "accuracy"); set!(set_all_players, "all-players"); set!(set_search_ph, "search-ph");
        set!(set_user_ph, "user-ph"); set!(set_mode_auto, "mode-auto"); set!(set_mode_quick, "mode-quick");
        set!(set_game_rating, "game-rating"); set!(set_volume, "volume"); set!(set_anims_s, "anims-s"); set!(set_dl_engine, "dl-engine"); set!(set_time_s, "time-s"); set!(set_auto_flip, "auto-flip"); set!(set_mode_balanced, "mode-balanced"); set!(set_mode_deep, "mode-deep"); set!(set_mode_custom, "mode-custom");
    }

    pub fn toast(&mut self, msg: &str) {
        if let Some(ui) = self.ui() {
            ui.set_toast_text(msg.into());
            ui.set_toast_visible(true);
            let weak = self.ui.clone();
            self.toast_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(2600), move || {
                if let Some(u) = weak.upgrade() {
                    u.set_toast_visible(false);
                }
            });
        }
    }

    // --------------------------------------------------- packs
    pub fn apply_pieces(&mut self) {
        let dir = packs::piece_dir(&self.root, &self.st.piece_pack);
        let mut v = vec![];
        for c in ['w', 'b'] {
            for p in ['p', 'n', 'b', 'r', 'q', 'k'] {
                // a pack may hold PNG or SVG pieces
                let png = dir.join(format!("{}{}.png", c, p));
                let file = if png.exists() { png } else { dir.join(format!("{}{}.svg", c, p)) };
                v.push(Image::load_from_path(&file).unwrap_or_default());
            }
        }
        self.piece_imgs = v.clone();
        if let Some(ui) = self.ui() {
            ui.set_piece_images(ModelRc::new(VecModel::from(v)));
        }
    }

    pub fn apply_sounds(&mut self) {
        platform::set_sounds(packs::sounds(&self.root, &self.st.sound_pack), self.st.volume);
    }

    pub fn apply_board(&mut self) {
        let b = packs::board(&self.root, &self.st.board_pack);
        if let Some(ui) = self.ui() {
            ui.set_light_col(hex_col(&b.light));
            ui.set_dark_col(hex_col(&b.dark));
            match b.image.as_ref().and_then(|p| Image::load_from_path(p).ok()) {
                Some(img) => {
                    ui.set_board_image(img);
                    ui.set_has_board_image(true);
                }
                None => ui.set_has_board_image(false),
            }
        }
    }

    pub fn pack_step(&mut self, kind: i32, d: i32) {
        if kind == 3 {
            if !self.anims.is_empty() {
                let i = self.anims.iter().position(|a| a.id == self.st.anim).unwrap_or(0) as i32;
                let n = self.anims.len() as i32;
                self.st.anim = self.anims[(i + d).rem_euclid(n) as usize].id.clone();
                self.save_settings();
                self.refresh();
            }
            return;
        }
        let (list, cur) = match kind {
            0 => (&self.pk_pieces, self.st.piece_pack.clone()),
            1 => (&self.pk_sounds, self.st.sound_pack.clone()),
            _ => (&self.pk_boards, self.st.board_pack.clone()),
        };
        if list.is_empty() {
            return;
        }
        let i = list.iter().position(|p| p.id == cur).unwrap_or(0) as i32;
        let n = list.len() as i32;
        let next = list[((i + d).rem_euclid(n)) as usize].id.clone();
        match kind {
            0 => {
                self.st.piece_pack = next;
                self.apply_pieces();
            }
            1 => {
                self.st.sound_pack = next;
                self.apply_sounds();
                platform::play("move");
            }
            _ => {
                self.st.board_pack = next;
                self.apply_board();
            }
        }
        self.save_settings();
        self.refresh();
    }

    // --------------------------------------------------- engine jobs
    pub fn search_opts(&self, p: &perf::Params) -> SearchOpts {
        SearchOpts {
            depth: p.depth,
            movetime: p.movetime,
            multipv: p.multipv,
            threads: p.threads,
            hash: p.hash,
            syzygy: self.st.syzygy.clone(),
            elo: 0,
        }
    }

    pub fn restart_search(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::new(AtomicBool::new(false));
        self.gen += 1;
        self.thinking = false;
        if !self.engine_present || self.engine_failed || self.game_over_at_head() || self.review_busy {
            return;
        }
        let gen = self.gen;
        let cancel = self.cancel.clone();
        let fen = self.game.fen();
        let position = self.game.uci_position();
        let prof = self.profile();
        let bot_turn = match self.mode {
            Mode::Bot(_, h) => self.game.at_head() && self.game.turn() != h,
            Mode::Free => false,
        };
        let task = self.live_task();
        let syz = self.st.syzygy.clone();
        let gopts = SearchOpts { depth: 13, movetime: 260, multipv: 2, threads: prof.threads.clamp(1, 4), hash: prof.hash.min(128), syzygy: syz.clone(), elo: 0 };
        // evaluates the displayed move and sends its grade (icon) to the window
        let grade_and_send = move |task: Option<LiveTask>, gopts: SearchOpts| {
            if let Some(t) = task {
                if let Some(g) = run_live_grade(&t, &gopts) {
                    let key = t.key.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        with_app(|a| a.apply_live_grade(key, g));
                    });
                }
            }
        };
        if bot_turn {
            let bot = match self.mode {
                Mode::Bot(bi, _) => self.bots[bi].clone(),
                _ => return,
            };
            self.thinking = true;
            let bot_ms = self.clock.as_ref().map(|c| c.get(self.game.turn() == Color::White));
            std::thread::spawn(move || {
                let opts = SearchOpts {
                    depth: 0,
                    movetime: {
                        let mt = (300 + bot.level * 160) as i64;
                        bot_ms.map(|ms| mt.min((ms / 25).max(60))).unwrap_or(mt) as i32
                    },
                    multipv: 1,
                    threads: prof.threads.clamp(1, 4),
                    hash: 0,
                    syzygy: syz,
                    elo: bot.elo,
                };
                let r = engine().search(&position, &opts, cancel.clone(), |_| {});
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let ok = r.is_ok();
                let _ = slint::invoke_from_event_loop(move || {
                    with_app(|a| match r {
                        Ok(best) => a.bot_reply(gen, best),
                        Err(e) => {
                            logf(&format!("bot move: {}", e.message()));
                            if a.gen == gen {
                                a.thinking = false;
                                a.engine_failed = true;
                                a.refresh();
                            }
                        }
                    });
                });
                // the human's move gets its icon while the bot's reply is already on the board
                if ok {
                    grade_and_send(task, gopts);
                }
            });
        } else if self.st.analysis || task.is_some() {
            let analysis_on = self.st.analysis;
            let opts = self.search_opts(&prof);
            std::thread::spawn(move || {
                grade_and_send(task, gopts);
                if cancel.load(Ordering::Relaxed) || !analysis_on {
                    return;
                }
                let mut lines: Vec<Info> = vec![];
                let mut last = Instant::now() - Duration::from_secs(1);
                let send = |lines: Vec<Info>, fen: String| {
                    let _ = slint::invoke_from_event_loop(move || {
                        with_app(|a| a.apply_lines(gen, fen, lines));
                    });
                };
                let r = engine().search(&position, &opts, cancel.clone(), |info| {
                    let i = (info.multipv.max(1) - 1) as usize;
                    if lines.len() <= i {
                        lines.resize(i + 1, Info::default());
                    }
                    lines[i] = info.clone();
                    if last.elapsed() > Duration::from_millis(160) {
                        last = Instant::now();
                        send(lines.clone(), fen.clone());
                    }
                });
                // even an interrupted search leaves its (partial) result in the cache,
                // so the evaluation bar and the move grades can use it
                if let Some(mut ev) = ev_from_infos(&fen, &lines) {
                    if ev.depth >= 8 {
                        if ev.depth < opts.depth && !cancel.load(Ordering::Relaxed) {
                            ev.cap_ms = opts.movetime as i64;
                        }
                        put_ev(&fen, ev);
                    }
                }
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                match r {
                    Ok(_) => send(lines.clone(), fen.clone()),
                    Err(e) => logf(&format!("analysis: {}", e.message())),
                }
            });
        }
    }

    pub fn apply_lines(&mut self, gen: u64, fen: String, lines: Vec<Info>) {
        if gen != self.gen {
            return;
        }
        self.lines = lines;
        self.lines_fen = fen;
        self.refresh();
    }

    pub fn bot_reply(&mut self, gen: u64, best: String) {
        if gen != self.gen {
            return;
        }
        self.thinking = false;
        let uci = best.split_whitespace().next().unwrap_or("").to_string();
        match self.game.play_uci(&uci) {
            Ok(rec) => self.after_move(&rec),
            Err(_) => {
                logf(&format!("bot returned an unplayable move: {}", best));
                self.refresh();
            }
        }
    }

    // --------------------------------------------------- moves
    /// Game over: the kings light up (winner green with a crown, loser red), then turn into badges.
    pub fn trigger_end_fx(&mut self) {
        if self.game.end().is_none() {
            return;
        }
        self.end_phase = 1;
        self.fx_timer.start(slint::TimerMode::SingleShot, Duration::from_millis(if self.st.mate_fx == "classic" { 2400 } else { 1200 }), || {
            with_app(|a| {
                a.end_phase = 2;
                a.refresh();
            });
        });
    }

    pub fn after_move(&mut self, rec: &MoveRec) {
        self.selected = None;
        self.drag_from = None;
        self.lines.clear();
        let animate = !self.suppress_anim;
        self.suppress_anim = false;
        platform::play(self.move_sound(self.game.moves.len().saturating_sub(1), true));
        self.clock_after_move();
        if animate {
            self.start_move_anim(rec.from, rec.to, rec.castle, true);
        }
        self.trigger_end_fx();
        self.restart_search();
        self.refresh();
    }

    pub fn try_move(&mut self, from: u8, to: u8) {
        if self.game.needs_promotion(from, to) {
            self.promo = Some((from, to));
            if let Some(ui) = self.ui() {
                ui.set_promo_white(self.game.turn() == Color::White);
                ui.set_promo_open(true);
            }
            self.selected = None;
            self.drag_from = None;
            self.refresh();
            return;
        }
        match self.game.play(from, to, None) {
            Ok(rec) => self.after_move(&rec),
            Err(_) => {
                platform::play("illegal");
                self.refresh();
            }
        }
    }

    pub fn promo_pick(&mut self, role: i32) {
        let r = match role {
            4 => Role::Queen,
            3 => Role::Rook,
            2 => Role::Bishop,
            _ => Role::Knight,
        };
        if let Some(ui) = self.ui() {
            ui.set_promo_open(false);
        }
        if let Some((f, t)) = self.promo.take() {
            if let Ok(rec) = self.game.play(f, t, Some(r)) {
                self.after_move(&rec);
            }
        }
    }

    pub fn board_down(&mut self, v: usize) {
        if self.tab == 9 {
            let sq = self.v2sq(v) as usize;
            self.ed.grid[sq] = if self.ed.tool >= 0 && self.ed.tool < 12 { self.ed.tool as i8 } else if self.ed.tool == 12 { -1 } else { self.ed.grid[sq] };
            self.refresh();
            return;
        }
        if !self.can_move() {
            return;
        }
        let sq = self.v2sq(v);
        if let Some(from) = self.selected {
            if self.targets().contains(&sq) {
                self.try_move(from, sq);
                return;
            }
        }
        let board = self.game.board();
        let p = board[sq as usize];
        let mine = p >= 0 && ((p < 6) == (self.game.turn() == Color::White));
        let allowed = match self.human_color() {
            Some(h) => (p < 6) == (h == Color::White),
            None => true,
        };
        if mine && allowed {
            self.selected = Some(sq);
            self.drag_from = Some(sq);
            if let Some(ui) = self.ui() {
                ui.set_drag_piece(p as i32);
            }
        } else {
            self.selected = None;
        }
        self.refresh();
    }

    pub fn board_up(&mut self, v: usize) {
        let from = match self.drag_from.take() {
            Some(f) => f,
            None => return,
        };
        if let Some(ui) = self.ui() {
            ui.set_drag_piece(-1);
        }
        let sq = self.v2sq(v);
        if sq != from {
            if self.targets().contains(&sq) {
                self.suppress_anim = true;
                self.try_move(from, sq);
                return;
            }
            platform::play("illegal");
            self.selected = None;
        }
        self.refresh();
    }

    // --------------------------------------------------- commands
    pub fn new_game_state(&mut self, g: Game) {
        // a running review belongs to the old game
        if self.review_busy {
            self.review_cancel.store(true, Ordering::Relaxed);
            self.review_busy = false;
            if let Some(ui) = self.ui() {
                ui.set_review_busy(false);
            }
        }
        self.game = g;
        self.game_id += 1;
        self.selected = None;
        self.drag_from = None;
        self.lines.clear();
        self.has_report = false;
        self.grades.clear();
        self.cc_current = None;
        self.clock = None;
        self.auto_flip = false;
        self.anim_active = None;
        self.anim_timer.stop();
        self.end_phase = 2;
        self.fx_timer.stop();
        self.rep_filter = None;
    }

    pub fn start_game(&mut self, bot: i32, side: i32, time_idx: i32, autoflip: bool) {
        let human = match side {
            0 => Color::White,
            1 => Color::Black,
            _ => {
                let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
                if n % 2 == 0 { Color::White } else { Color::Black }
            }
        };
        self.new_game_state(Game::new());
        self.mode = if bot >= 0 && (bot as usize) < self.bots.len() { Mode::Bot(bot as usize, human) } else { Mode::Free };
        self.flipped = matches!(self.mode, Mode::Bot(_, Color::Black));
        let tc = crate::clock::TIMES[(time_idx.max(0) as usize).min(crate::clock::TIMES.len() - 1)];
        self.clock = if tc.1 > 0 { Some(crate::clock::Clock::new(tc.1, tc.2)) } else { None };
        self.auto_flip = autoflip && matches!(self.mode, Mode::Free);
        self.tab = 0;
        platform::play("game-start");
        self.restart_search();
        self.refresh();
    }

    pub fn undo(&mut self) {
        let n = self.game.moves.len();
        if n == 0 || !self.game.at_head() || self.review_busy || self.clock.is_some() {
            return;
        }
        let k = match self.mode {
            Mode::Bot(_, h) => {
                if self.game.at_head() && self.game.turn() == h { 2 } else { 1 }
            }
            Mode::Free => 1,
        };
        let last = self.game.moves.last().cloned();
        self.game.undo(k.min(n));
        self.selected = None;
        self.lines.clear();
        if let Some(rec) = last {
            platform::play("move");
            if k == 1 {
                self.start_move_anim(rec.from, rec.to, rec.castle, false);
            }
        }
        self.restart_search();
        self.refresh();
    }

    pub fn resign(&mut self) {
        let loser = match self.mode {
            Mode::Bot(_, h) => h,
            Mode::Free => self.game.turn(),
        };
        self.game.resign(loser);
        self.selected = None;
        platform::play("game-end");
        self.trigger_end_fx();
        self.restart_search();
        self.refresh();
    }

    pub fn goto(&mut self, ply: usize) {
        let old = self.game.view;
        self.game.goto(ply);
        let new = self.game.view;
        self.selected = None;
        self.lines.clear();
        self.anim_active = None;
        self.anim_timer.stop();
        if let Some(u) = self.ui() {
            u.set_anim1_on(false);
            u.set_anim2_on(false);
        }
        if new != old {
            self.nav_feedback(old, new);
        }
        self.restart_search();
        self.refresh();
    }

    pub fn nav(&mut self, kind: i32) {
        let v = self.game.view;
        let n = self.game.moves.len();
        let target = match kind {
            0 => 0,
            1 => v.saturating_sub(1),
            2 => (v + 1).min(n),
            _ => n,
        };
        if target != v {
            self.goto(target);
        }
    }

    pub fn set_tab(&mut self, tab: i32) {
        self.tab = tab;
        if tab == 9 {
            self.ed_from_board();
        }
        self.selected = None;
        self.drag_from = None;
        self.refresh();
    }

    pub fn set_mode(&mut self, idx: i32) {
        self.st.mode = ["auto", "quick", "balanced", "deep", "custom"][idx.clamp(0, 4) as usize].to_string();
        self.save_settings();
        self.lines.clear();
        self.restart_search();
        self.refresh();
    }

    pub fn copy_fen(&mut self) {
        let ok = platform::clipboard_set(&self.game.fen());
        let m = if ok { self.tr().copied } else { self.tr().invalid };
        self.toast(m);
    }

    pub fn load_text(&mut self, text: &str) -> bool {
        let text = text.trim();
        let looks_fen = !text.contains('[') && !text.contains('\n') && text.contains('/');
        let g = if looks_fen { Game::from_fen(text) } else { Game::from_pgn(text).or_else(|_| Game::from_fen(text)) };
        match g {
            Ok(mut g) => {
                g.goto(g.moves.len());
                self.new_game_state(g);
                self.mode = Mode::Free;
                self.flipped = false;
                platform::play("game-start");
                self.restart_search();
                self.refresh();
                true
            }
            Err(_) => false,
        }
    }

    pub fn paste(&mut self) {
        let ok = platform::clipboard_get().map(|s| self.load_text(&s)).unwrap_or(false);
        let m = if ok { self.tr().loaded } else { self.tr().invalid };
        self.toast(m);
    }

    pub fn load_pgn(&mut self) {
        if let Some(p) = platform::pick_pgn_open() {
            let ok = std::fs::read_to_string(&p).map(|s| self.load_text(&s)).unwrap_or(false);
            let m = if ok { self.tr().loaded } else { self.tr().invalid };
            self.toast(m);
        }
    }

    pub fn save_pgn(&mut self) {
        if let Some(p) = platform::pick_pgn_save() {
            let (w, b) = match self.mode {
                Mode::Bot(bi, h) => {
                    let bn = self.bots[bi].name.clone();
                    if h == Color::White { (self.tr().you.to_string(), bn) } else { (bn, self.tr().you.to_string()) }
                }
                Mode::Free => ("White".to_string(), "Black".to_string()),
            };
            let ok = std::fs::write(&p, self.game.pgn(&w, &b)).is_ok();
            let m = if ok { self.tr().saved } else { self.tr().invalid };
            self.toast(m);
        }
    }

    /// Plays a SAN move from the current position (used by the explorer).
    pub fn play_san(&mut self, san: &str) {
        if !self.can_move() {
            return;
        }
        let pos = self.game.current().clone();
        if let Some(m) = san.parse::<shakmaty::san::San>().ok().and_then(|s| s.to_move(&pos).ok()) {
            if let shakmaty::uci::UciMove::Normal { from, to, promotion } = shakmaty::uci::UciMove::from_standard(&m) {
                if let Ok(rec) = self.game.play(u32::from(from) as u8, u32::from(to) as u8, promotion) {
                    self.after_move(&rec);
                }
            }
        }
    }

    /// Starts a new free game from a line of SAN moves (openings / traps).
    pub fn load_san_line(&mut self, moves: &str) {
        let mut g = Game::new();
        for tok in moves.split_whitespace() {
            let pos = g.head().clone();
            let m = match tok.parse::<shakmaty::san::San>().ok().and_then(|s| s.to_move(&pos).ok()) {
                Some(m) => m,
                None => break,
            };
            if let shakmaty::uci::UciMove::Normal { from, to, promotion } = shakmaty::uci::UciMove::from_standard(&m) {
                if g.play(u32::from(from) as u8, u32::from(to) as u8, promotion).is_err() {
                    break;
                }
            }
        }
        self.new_game_state(g);
        self.mode = Mode::Free;
        self.flipped = false;
        self.tab = 1;
        self.restart_search();
        self.refresh();
    }
}

const TRICKY_ARROW: usize = usize::MAX;

/// An arrow for an engine move, in the board's 800x800 coordinate space.
fn arrow_path(app: &App, uci: &str, rank_i: usize) -> Option<Arrow> {
    if uci.len() < 4 {
        return None;
    }
    let sq = |s: &str| -> Option<u8> {
        let b = s.as_bytes();
        if b.len() < 2 || !(b'a'..=b'h').contains(&b[0]) || !(b'1'..=b'8').contains(&b[1]) {
            return None;
        }
        Some((b[0] - b'a') + 8 * (b[1] - b'1'))
    };
    let (a, b) = (sq(&uci[0..2])?, sq(&uci[2..4])?);
    let ctr = |s: u8| -> (f32, f32) {
        let v = app.sq2v(s);
        (((v % 8) as f32 + 0.5) * 100.0, ((v / 8) as f32 + 0.5) * 100.0)
    };
    let (ax, ay) = ctr(a);
    let (bx, by) = ctr(b);
    let (dx, dy) = (bx - ax, by - ay);
    let len = (dx * dx + dy * dy).sqrt().max(1.0);
    let (ux, uy) = (dx / len, dy / len);
    let (nx, ny) = (-uy, ux);
    let (hw, hh, hl) = (10.0f32, 27.0f32, 38.0f32);
    let (sx, sy) = (ax + ux * 14.0, ay + uy * 14.0);
    let (ex, ey) = (bx - ux * 6.0, by - uy * 6.0);
    let (jx, jy) = (ex - ux * hl, ey - uy * hl);
    let pts = [
        (sx + nx * hw, sy + ny * hw), (jx + nx * hw, jy + ny * hw), (jx + nx * hh, jy + ny * hh),
        (ex, ey), (jx - nx * hh, jy - ny * hh), (jx - nx * hw, jy - ny * hw), (sx - nx * hw, sy - ny * hw),
    ];
    let mut cmd = format!("M {:.1} {:.1}", pts[0].0, pts[0].1);
    for p in &pts[1..] {
        cmd += &format!(" L {:.1} {:.1}", p.0, p.1);
    }
    cmd += " Z";
    let color = match rank_i {
        TRICKY_ARROW => slint::Color::from_argb_u8(205, 123, 97, 249),
        0 => slint::Color::from_argb_u8(190, 61, 220, 151),
        1 => slint::Color::from_argb_u8(150, 90, 169, 255),
        _ => slint::Color::from_argb_u8(130, 255, 182, 72),
    };
    Some(Arrow { cmd: cmd.into(), col: color })
}

pub fn bots_model(bots: &[Bot], imgs: &[Image]) -> ModelRc<BotItem> {
    ModelRc::new(VecModel::from(
        bots.iter().zip(imgs.iter()).map(|(b, im)| BotItem { name: b.name.clone().into(), elo: format!("ELO {}", b.elo).into(), avatar: im.clone() }).collect::<Vec<_>>(),
    ))
}

pub fn build_openings() -> HashMap<String, String> {
    let mut best: HashMap<String, (i32, String)> = HashMap::new();
    for o in crate::data::OPENINGS.iter() {
        let k = fen_key(&o.fen);
        let name = o.name.split_once(": ").map(|x| x.1).unwrap_or(&o.name).to_string();
        match best.get(&k) {
            Some((c, _)) if *c >= o.count => {}
            _ => {
                best.insert(k, (o.count, name));
            }
        }
    }
    best.into_iter().map(|(k, (_, n))| (k, n)).collect()
}

