// Move classification ("game review"): a port of review.js.
// Scores become win percentages (Lichess curve); a move is judged by how many
// win-% points it gives away compared with the engine's best move.

use shakmaty::san::SanPlus;
use shakmaty::uci::UciMove;
use shakmaty::{Chess, Color, Position, Role};

use crate::game::parse_fen;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Grade {
    Brilliant,
    Great,
    Best,
    Excellent,
    Good,
    Book,
    Forced,
    Inaccuracy,
    Mistake,
    Miss,
    Blunder,
    MissedWin,
}

impl Grade {
    pub const ORDER: [Grade; 12] = [
        Grade::Brilliant, Grade::Great, Grade::Best, Grade::Excellent, Grade::Good, Grade::Book,
        Grade::Forced, Grade::Inaccuracy, Grade::Mistake, Grade::Miss, Grade::Blunder, Grade::MissedWin,
    ];
    pub fn key(self) -> &'static str {
        match self {
            Grade::Brilliant => "brilliant",
            Grade::Great => "great",
            Grade::Best => "best",
            Grade::Excellent => "excellent",
            Grade::Good => "good",
            Grade::Book => "book",
            Grade::Forced => "forced",
            Grade::Inaccuracy => "inaccuracy",
            Grade::Mistake => "mistake",
            Grade::Miss => "miss",
            Grade::Blunder => "blunder",
            Grade::MissedWin => "missedwin",
        }
    }
    pub fn from_key(k: &str) -> Option<Grade> {
        Grade::ORDER.iter().copied().find(|g| g.key() == k)
    }
    pub fn color(self) -> u32 {
        match self {
            Grade::Brilliant => 0x27c2a3,
            Grade::Great => 0x749abf,
            Grade::Best => 0x81b64c,
            Grade::Excellent => 0x81b64c,
            Grade::Good => 0x77925f,
            Grade::Book => 0xd5a47c,
            Grade::Forced => 0x95af8a,
            Grade::Inaccuracy => 0xf8c631,
            Grade::Mistake => 0xffa459,
            Grade::Miss => 0xff7769,
            Grade::Blunder => 0xfa412d,
            Grade::MissedWin => 0xdbac16,
        }
    }
    /// good news (+1), neutral (0) or bad (-1) — used for tinting
    pub fn bad(self) -> bool {
        matches!(self, Grade::Inaccuracy | Grade::Mistake | Grade::Miss | Grade::Blunder | Grade::MissedWin)
    }
}

pub struct Cfg {
    pub best_eps: f64,
    pub excellent: f64,
    pub good: f64,
    pub inaccuracy: f64,
    pub mistake: f64,
    pub great_gap: f64,
    pub brilliant_min_after: f64,
    pub brilliant_max_alt: f64,
    pub min_sacrifice: i32,
    pub miss_prev: f64,
    pub miss_min: f64,
    pub missed_win_before: f64,
    pub missed_win_after: f64,
    pub missed_win_drop: f64,
}

pub const CFG: Cfg = Cfg {
    best_eps: 0.4, excellent: 2.0, good: 5.0, inaccuracy: 10.0, mistake: 20.0, great_gap: 12.0,
    brilliant_min_after: 45.0, brilliant_max_alt: 90.0, min_sacrifice: 2, miss_prev: 10.0, miss_min: 6.0,
    missed_win_before: 80.0, missed_win_after: 62.0, missed_win_drop: 12.0,
};

#[derive(Clone, Debug, Default)]
pub struct LineEv {
    pub cp: Option<i32>,
    pub mate: Option<i32>,
    pub pv: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Term {
    Mate,
    Draw,
}

/// Engine result for one position; scores are from the side to move's view.
#[derive(Clone, Debug, Default)]
pub struct Ev {
    pub white_to_move: bool,
    pub depth: i32,
    pub lines: Vec<LineEv>,
    pub terminal: Option<Term>,
    pub cap_ms: i64,
}

pub fn score_cp(l: &LineEv) -> f64 {
    if let Some(m) = l.mate {
        let m = m as f64;
        return if m > 0.0 { 30000.0 - m * 100.0 } else { -30000.0 - m * 100.0 };
    }
    l.cp.unwrap_or(0) as f64
}

pub fn win_pct(cp: f64) -> f64 {
    50.0 + 50.0 * (2.0 / (1.0 + (-0.00368208 * cp).exp()) - 1.0)
}

pub fn line_win(l: &LineEv) -> f64 {
    win_pct(score_cp(l))
}

/// Win % for the given colour from an evaluation record.
pub fn ev_win(ev: &Ev, white: bool) -> Option<f64> {
    let w = match ev.terminal {
        Some(Term::Draw) => return Some(50.0),
        Some(Term::Mate) => 0.0, // the side to move has been checkmated
        None => line_win(ev.lines.first()?),
    };
    Some(if ev.white_to_move == white { w } else { 100.0 - w })
}

fn mat(pos: &Chess, c: Color) -> i32 {
    let b = pos.board();
    let mut s = 0;
    for (role, v) in [(Role::Pawn, 1), (Role::Knight, 3), (Role::Bishop, 3), (Role::Rook, 5), (Role::Queen, 9)] {
        s += v * (b.by_role(role) & b.by_color(c)).count() as i32;
    }
    s
}

/// Did the mover give up real material that the engine's own line never wins back?
pub fn is_sacrifice(before_fen: &str, white: bool, uci: &str, ev_b: &Ev) -> bool {
    let line = match ev_b.lines.iter().find(|l| l.pv.first().map(|s| s.as_str()) == Some(uci)) {
        Some(l) if l.pv.len() >= 2 => l,
        _ => return false,
    };
    let mating = matches!(line.mate, Some(m) if m > 0);
    if !mating && line.pv.len() < 4 {
        return false;
    }
    let mut g = match parse_fen(before_fen) {
        Ok(g) => g,
        Err(_) => return false,
    };
    let me = if white { Color::White } else { Color::Black };
    let base = mat(&g, me) - mat(&g, !me);
    let mut diffs = vec![];
    for u in line.pv.iter().take(6) {
        let m = match u.parse::<UciMove>().ok().and_then(|x| x.to_move(&g).ok()) {
            Some(m) => m,
            None => break,
        };
        g.play_unchecked(&m);
        diffs.push(mat(&g, me) - mat(&g, !me) - base);
    }
    if diffs.len() < 2 {
        return false;
    }
    let down = |d: i32| d <= -CFG.min_sacrifice;
    if !down(diffs[1]) {
        return false;
    }
    if mating {
        return true;
    }
    let mut last = diffs.len() - 1;
    if last % 2 == 0 {
        last -= 1;
    }
    last >= 3 && down(diffs[last])
}

pub struct Loss {
    pub loss: f64,
    pub w_best: f64,
    pub w_played: f64,
    pub is_top: bool,
}

pub fn move_loss(white: bool, uci: &str, ev_b: &Ev, ev_a: Option<&Ev>) -> Option<Loss> {
    let best = ev_b.lines.first()?;
    let w_best = line_win(best);
    let is_top = best.pv.first().map(|s| s.as_str()) == Some(uci);
    let played = ev_b.lines.iter().find(|l| l.pv.first().map(|s| s.as_str()) == Some(uci));
    let w_played = if is_top {
        w_best
    } else {
        let w_after = ev_a.and_then(|e| ev_win(e, white));
        let w_line = played.map(line_win);
        match (w_after, w_line) {
            (Some(a), Some(_)) if ev_a.map(|e| e.depth).unwrap_or(0) >= ev_b.depth => a,
            (Some(a), None) => a,
            (_, Some(l)) => l,
            (None, None) => return None,
        }
    };
    Some(Loss { loss: (w_best - w_played).max(0.0), w_best, w_played, is_top })
}

pub struct Ctx<'a> {
    pub white: bool,
    pub uci: &'a str,
    pub before_fen: &'a str,
    pub is_book: bool,
    pub legal_before: usize,
    pub ev_b: Option<&'a Ev>,
    pub ev_a: Option<&'a Ev>,
    pub prev_loss: Option<f64>,
    pub is_recapture: bool,
}

#[derive(Clone, Debug)]
pub struct Graded {
    pub grade: Grade,
    pub loss: f64,
    pub best_san: String,
}

pub fn classify(c: &Ctx) -> Option<Graded> {
    if c.is_book {
        return Some(Graded { grade: Grade::Book, loss: 0.0, best_san: String::new() });
    }
    if c.legal_before == 1 {
        return Some(Graded { grade: Grade::Forced, loss: 0.0, best_san: String::new() });
    }
    let ev_b = c.ev_b?;
    let l = move_loss(c.white, c.uci, ev_b, c.ev_a)?;
    let (loss, w_best, w_played, is_top) = (l.loss, l.w_best, l.w_played, l.is_top);
    let alt = ev_b.lines.iter().find(|x| x.pv.first().map(|s| s.as_str()) != Some(c.uci));
    let w_alt = alt.map(line_win);
    let sacrifice = c.legal_before > 1 && is_sacrifice(c.before_fen, c.white, c.uci, ev_b);
    let cf = &CFG;
    let grade = if w_best >= cf.missed_win_before && w_played <= cf.missed_win_after && loss >= cf.missed_win_drop {
        Grade::MissedWin
    } else if is_top || loss <= cf.best_eps {
        let mates = c.ev_a.map(|e| e.terminal.is_some()).unwrap_or(false);
        if !mates && sacrifice && w_played >= cf.brilliant_min_after && w_alt.map(|a| a <= cf.brilliant_max_alt).unwrap_or(true) {
            Grade::Brilliant
        } else if !mates && !c.is_recapture && w_alt.map(|a| w_best - a >= cf.great_gap).unwrap_or(false) {
            Grade::Great
        } else {
            Grade::Best
        }
    } else if c.prev_loss.map(|p| p >= cf.miss_prev).unwrap_or(false) && loss >= cf.miss_min && loss <= cf.mistake {
        Grade::Miss
    } else if loss <= cf.excellent {
        Grade::Excellent
    } else if loss <= cf.good {
        Grade::Good
    } else if loss <= cf.inaccuracy {
        Grade::Inaccuracy
    } else if loss <= cf.mistake {
        Grade::Mistake
    } else {
        Grade::Blunder
    };
    // the engine's preferred move, in SAN
    let mut best_san = String::new();
    if let Some(b) = ev_b.lines.first().and_then(|l| l.pv.first()) {
        if b != c.uci {
            if let Ok(pos) = parse_fen(c.before_fen) {
                if let Some(m) = b.parse::<UciMove>().ok().and_then(|u| u.to_move(&pos).ok()) {
                    best_san = SanPlus::from_move(pos, &m).to_string();
                }
            }
        }
    }
    Some(Graded { grade, loss, best_san })
}

/// Rough performance rating estimated from the accuracy (an estimate, not a measurement).
pub fn est_rating(acc: f64) -> i32 {
    const PTS: [(f64, f64); 9] = [(0.0, 100.0), (40.0, 300.0), (60.0, 600.0), (70.0, 800.0), (80.0, 1050.0), (85.0, 1350.0), (90.0, 1750.0), (95.0, 2300.0), (100.0, 3000.0)];
    let a = acc.clamp(0.0, 100.0);
    for w in PTS.windows(2) {
        if a <= w[1].0 {
            let t = (a - w[0].0) / (w[1].0 - w[0].0);
            let v = w[0].1 + t * (w[1].1 - w[0].1);
            return ((v / 50.0).round() * 50.0) as i32;
        }
    }
    3000
}

pub fn move_accuracy(loss: f64) -> f64 {
    (103.1668 * (-0.04354 * loss).exp() - 3.1669).clamp(0.0, 100.0)
}

#[derive(Clone, Debug, Default)]
pub struct SideSum {
    pub acc: Option<f64>,
    pub counts: std::collections::HashMap<&'static str, u32>,
    pub n: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub w: SideSum,
    pub b: SideSum,
}

/// moves: (white?, grade, loss)
pub fn summarize(moves: &[(bool, Option<(Grade, f64)>)]) -> Summary {
    let mut out = Summary::default();
    let (mut sw, mut sb) = (0.0, 0.0);
    for (white, g) in moves {
        let (grade, loss) = match g {
            Some(x) => *x,
            None => continue,
        };
        let side = if *white { &mut out.w } else { &mut out.b };
        *side.counts.entry(grade.key()).or_insert(0) += 1;
        if matches!(grade, Grade::Book | Grade::Forced) {
            continue;
        }
        if *white {
            sw += move_accuracy(loss);
        } else {
            sb += move_accuracy(loss);
        }
        side.n += 1;
    }
    out.w.acc = if out.w.n > 0 { Some(sw / out.w.n as f64) } else { None };
    out.b.acc = if out.b.n > 0 { Some(sb / out.b.n as f64) } else { None };
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(white_to_move: bool, depth: i32, lines: &[(i32, &[&str])]) -> Ev {
        Ev {
            white_to_move,
            depth,
            lines: lines.iter().map(|(cp, pv)| LineEv { cp: Some(*cp), mate: None, pv: pv.iter().map(|s| s.to_string()).collect() }).collect(),
            terminal: None,
            cap_ms: 0,
        }
    }
    const START: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

    #[test]
    fn win_curve_matches_lichess() {
        assert!((win_pct(0.0) - 50.0).abs() < 1e-9);
        assert!(win_pct(300.0) > 70.0 && win_pct(300.0) < 80.0);
        assert!((win_pct(-200.0) + win_pct(200.0) - 100.0).abs() < 1e-9);
    }

    fn graded(played: &str, ev_b: &Ev, ev_a: &Ev, prev_loss: Option<f64>) -> Graded {
        classify(&Ctx { white: true, uci: played, before_fen: START, is_book: false, legal_before: 20, ev_b: Some(ev_b), ev_a: Some(ev_a), prev_loss, is_recapture: false }).unwrap()
    }

    #[test]
    fn grades_by_win_percent_lost() {
        let b = ev(true, 18, &[(60, &["e2e4"]), (50, &["d2d4"])]);
        // top move
        let a_best = ev(false, 18, &[(-60, &["e7e5"])]);
        assert_eq!(graded("e2e4", &b, &a_best, None).grade, Grade::Best);
        // second line, a hair worse -> excellent
        let a2 = ev(false, 18, &[(-45, &["d7d5"])]);
        assert_eq!(graded("d2d4", &b, &a2, None).grade, Grade::Excellent);
        // gives away ~15 win-% -> mistake; ~35 -> blunder
        let a3 = ev(false, 18, &[(120, &["e7e5"])]);
        assert_eq!(graded("a2a3", &b, &a3, None).grade, Grade::Mistake);
        let a4 = ev(false, 18, &[(600, &["e7e5"])]);
        assert_eq!(graded("a2a3", &b, &a4, None).grade, Grade::Blunder);
    }

    #[test]
    fn only_move_is_great_and_missed_win_is_flagged() {
        let b = ev(true, 18, &[(300, &["e2e4"]), (-300, &["d2d4"])]);
        let a = ev(false, 18, &[(-300, &["e7e5"])]);
        assert_eq!(graded("e2e4", &b, &a, None).grade, Grade::Great);
        // clearly winning (+9) -> played a move that leaves it equal
        let b2 = ev(true, 18, &[(900, &["e2e4"]), (200, &["d2d4"])]);
        let a2 = ev(false, 18, &[(-20, &["e7e5"])]);
        assert_eq!(graded("a2a3", &b2, &a2, None).grade, Grade::MissedWin);
    }

    #[test]
    fn rating_estimate_is_monotonic() {
        assert!(est_rating(79.0) < est_rating(90.0));
        assert_eq!(est_rating(80.0), 1050);
        assert!(est_rating(0.0) >= 100);
    }

    #[test]
    fn book_forced_and_accuracy() {
        let mut c = Ctx { white: true, uci: "e2e4", before_fen: START, is_book: true, legal_before: 20, ev_b: None, ev_a: None, prev_loss: None, is_recapture: false };
        assert_eq!(classify(&c).unwrap().grade, Grade::Book);
        c.is_book = false;
        c.legal_before = 1;
        assert_eq!(classify(&c).unwrap().grade, Grade::Forced);
        assert!(move_accuracy(0.0) > 99.9 && move_accuracy(50.0) < 15.0);
        let s = summarize(&[(true, Some((Grade::Best, 0.0))), (false, Some((Grade::Blunder, 40.0))), (true, Some((Grade::Book, 0.0)))]);
        assert_eq!(s.w.n, 1);
        assert_eq!(s.w.counts["book"], 1);
        assert!(s.w.acc.unwrap() > 99.0 && s.b.acc.unwrap() < 20.0);
    }

    #[test]
    fn queen_sacrifice_that_mates_is_brilliant() {
        // Black king h8 boxed by its own pawns; Qxh7+!? style: white sacs the queen for mate.
        let fen = "6rk/6pp/8/8/8/8/1Q6/K6R w - - 0 1";
        // 1.Qb2-... use a clean mating sacrifice: Qxg7+ Rxg7 Rh... build PV by hand
        let _ = fen;
        let fen = "5rk1/5ppp/8/8/8/8/5PPP/3QR1K1 w - - 0 1"; // 1.Qd8 Rxd8 2.Re8# (back-rank)
        let mut b = ev(true, 20, &[(0, &["d1d8", "f8d8", "e1e8"])]);
        b.lines[0].cp = None;
        b.lines[0].mate = Some(2);
        assert!(is_sacrifice(fen, true, "d1d8", &b));
        let a = ev(false, 20, &[(-3000, &["f8d8"])]);
        let g = classify(&Ctx { white: true, uci: "d1d8", before_fen: fen, is_book: false, legal_before: 30, ev_b: Some(&b), ev_a: Some(&a), prev_loss: None, is_recapture: false }).unwrap();
        assert_eq!(g.grade, Grade::Brilliant);
    }
}
