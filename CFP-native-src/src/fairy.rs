//! Fairy-Stockfish plays the variants. It lives in engines/variants/ and is
//! only used while a variant game runs; the selected engine is never changed.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

pub fn path() -> PathBuf {
    PathBuf::from(crate::engine::engines_dir()).join("variants").join("fairy.exe")
}

pub fn available() -> bool {
    path().is_file()
}

/// `position` follows "position fen"; `variant` is the game's variant number.
pub fn best_move(variant: u8, elo: i32, position: &str) -> Option<String> {
    let name = match variant {
        1 => "3check",
        2 => "kingofthehill",
        _ => "chess",
    };
    let mut cmd = Command::new(path());
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.spawn().ok()?;
    let mut input = child.stdin.take()?;
    writeln!(input, "uci\nsetoption name UCI_Variant value {}", name).ok()?;
    if variant == 3 {
        writeln!(input, "setoption name UCI_Chess960 value true").ok()?;
    }
    if elo < 2850 {
        writeln!(input, "setoption name UCI_LimitStrength value true\nsetoption name UCI_Elo value {}", elo.max(500)).ok()?;
    }
    let position = with_check_counters(variant, position);
    writeln!(input, "isready\nposition fen {}\ngo movetime 800", position).ok()?;
    let out = BufReader::new(child.stdout.take()?);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in out.lines().map_while(Result::ok) {
            if let Some(rest) = line.strip_prefix("bestmove ") {
                let _ = tx.send(rest.split_whitespace().next().unwrap_or("").to_string());
                break;
            }
        }
    });
    let best = rx.recv_timeout(std::time::Duration::from_secs(15)).ok().filter(|m| m != "(none)" && !m.is_empty());
    let _ = writeln!(input, "quit");
    let _ = child.kill();
    let _ = child.wait();
    best
}

/// A legal Chess960 move (a capture if there is one) for when the engine fails.
pub fn spare_move(pos: &shakmaty::Chess) -> Option<String> {
    use shakmaty::{CastlingMode, Position};
    let moves = pos.legal_moves();
    let m = moves.iter().find(|m| m.is_capture()).or_else(|| moves.first())?;
    Some(shakmaty::uci::UciMove::from_move(m, CastlingMode::Chess960).to_string())
}

/// Three-check FENs carry the checks still needed ("3+3") before the move
/// clocks. Without it Fairy-Stockfish reads "0 1" as the counters, thinks one
/// check wins, and answers "(none)" after the first check of the game.
fn with_check_counters(variant: u8, position: &str) -> String {
    if variant != 1 {
        return position.to_string();
    }
    let mut parts: Vec<&str> = position.split(' ').collect();
    if parts.len() >= 6 {
        parts.insert(4, "3+3");
    }
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    #[test]
    fn three_check_counters_are_added_once_before_the_clocks() {
        let p = "8/8/8/8/8/8/8/K6k w - - 0 1 moves a1a2";
        assert_eq!(super::with_check_counters(1, p), "8/8/8/8/8/8/8/K6k w - - 3+3 0 1 moves a1a2");
        assert_eq!(super::with_check_counters(2, p), p);
    }
}
