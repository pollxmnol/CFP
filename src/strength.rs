//! Bot strength (ELO 100..3200) and playing style.
//! Stockfish limits itself from 1320 upwards; below that the move is chosen
//! among its best candidates, never at random from all legal moves.

use shakmaty::uci::UciMove;
use shakmaty::{Chess, Color, Move, Position, Role};

use crate::engine::Info;

pub const UCI_FLOOR: i32 = 1320;
pub const FULL: i32 = 3200;

pub struct Plan {
    pub depth: i32,
    pub movetime: i32,
    pub multipv: i32,
    pub uci_elo: i32, // 0 = no limit
}

pub fn plan(elo: i32, style: &str) -> Plan {
    if elo < UCI_FLOOR {
        let depth = if elo < 500 { 5 } else if elo < 900 { 6 } else { 8 };
        Plan { depth, movetime: 1500, multipv: if elo < 500 { 16 } else { 10 }, uci_elo: 0 }
    } else {
        let multipv = if style == "neutral" { 1 } else { 5 };
        let movetime = if elo >= FULL { 2500 } else { 700 + (elo - UCI_FLOOR) / 2 };
        Plan { depth: 0, movetime, multipv, uci_elo: if elo >= FULL { 0 } else { elo } }
    }
}

/// Translation key of the title that goes with a rating.
pub fn title(elo: i32) -> &'static str {
    match elo {
        ..=999 => "rank-1",
        1000..=1599 => "rank-2",
        1600..=1999 => "rank-3",
        2000..=2399 => "rank-4",
        2400..=2699 => "rank-5",
        2700..=3199 => "rank-6",
        _ => "rank-max",
    }
}

fn score(i: &Info) -> i32 {
    match i.mate {
        Some(m) if m > 0 => 10_000 - m * 10,
        Some(m) => -10_000 - m * 10,
        None => i.cp.unwrap_or(0),
    }
}

fn find(pos: &Chess, uci: &str) -> Option<Move> {
    uci.parse::<UciMove>().ok()?.to_move(pos).ok()
}

/// How much a move suits the style (0 = indifferent).
fn flavour(pos: &Chess, m: &Move, style: &str) -> i32 {
    let mut after = pos.clone();
    after.play_unchecked(m);
    let forward = match (m.from(), pos.turn()) {
        (Some(f), Color::White) => m.to().rank() as i32 - f.rank() as i32,
        (Some(f), Color::Black) => f.rank() as i32 - m.to().rank() as i32,
        _ => 0,
    };
    match style {
        "agg" => 3 * after.is_check() as i32 + 2 * m.is_capture() as i32 + (forward > 0) as i32,
        "def" => {
            let queen_trade = m.role() == Role::Queen && m.capture() == Some(Role::Queen);
            3 * m.is_castle() as i32 + 2 * queen_trade as i32 + (forward < 0) as i32 + (m.role() != Role::King && !m.is_capture() && forward <= 1) as i32
        }
        _ => 0,
    }
}

/// The move to play. `lines` are the engine's candidates, `best` its own choice,
/// `roll` a random number in 0..1.
pub fn choose(elo: i32, style: &str, pos: &Chess, lines: &[Info], best: &str, roll: f64) -> String {
    let mut c: Vec<(String, Move, i32)> = lines
        .iter()
        .filter_map(|l| {
            let uci = l.pv.first()?.to_string();
            let m = find(pos, &uci)?;
            Some((uci, m, score(l)))
        })
        .collect();
    c.sort_by_key(|x| -x.2);
    let Some(top) = c.first().map(|x| (x.0.clone(), x.2)) else { return best.to_string() };
    if elo >= UCI_FLOOR {
        // keep the engine's strength: only swap for a near-equal move that fits the style
        let Some(own) = c.iter().find(|x| x.0 == best) else { return best.to_string() };
        let window = (60 - (elo - UCI_FLOOR) * 55 / (FULL - UCI_FLOOR)).max(5);
        let mut pick = (best.to_string(), flavour(pos, &own.1, style));
        for x in c.iter().filter(|x| x.2 >= own.2 - window) {
            let f = flavour(pos, &x.1, style);
            if f > pick.1 {
                pick = (x.0.clone(), f);
            }
        }
        return pick.0;
    }
    // a mate in one is seen from 500 upwards
    if elo >= 500 && top.1 >= 9_990 {
        return top.0;
    }
    let k = ((elo - 100) as f64 / (UCI_FLOOR - 100) as f64).clamp(0.0, 1.0);
    let temperature = 280.0 - 250.0 * k;
    let worst_loss = (700.0 - 580.0 * k) as i32;
    let weights: Vec<f64> = c
        .iter()
        .map(|x| {
            let loss = top.1 - x.2;
            if loss > worst_loss {
                0.0
            } else {
                (-(loss as f64) / temperature).exp() * (1.0 + 0.25 * flavour(pos, &x.1, style) as f64)
            }
        })
        .collect();
    let mut left = roll * weights.iter().sum::<f64>();
    for (x, w) in c.iter().zip(&weights) {
        left -= w;
        if *w > 0.0 && left <= 0.0 {
            return x.0.clone();
        }
    }
    top.0
}

/// Uniform number in 0..1 from the clock.
pub fn roll() -> f64 {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    (n.wrapping_mul(2_654_435_761) % 1_000_000) as f64 / 1_000_000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(uci: &str, cp: i32) -> Info {
        Info { cp: Some(cp), pv: vec![uci.into()], ..Info::default() }
    }

    #[test]
    fn weak_bots_never_play_a_huge_blunder_and_titles_match() {
        let pos = Chess::default();
        let lines = [line("e2e4", 30), line("d2d4", 20), line("g2g4", -900)];
        for elo in [100, 800, 1300] {
            for r in 0..20 {
                assert_ne!(choose(elo, "neutral", &pos, &lines, "e2e4", r as f64 / 20.0), "g2g4");
            }
        }
        assert_eq!(choose(2000, "neutral", &pos, &lines, "e2e4", 0.9), "e2e4");
        assert_eq!((title(900), title(1500), title(3000), title(3200)), ("rank-1", "rank-2", "rank-6", "rank-max"));
    }
}
