//! Maia: human-like opponents run by lc0 with one search node.
//! Files go in engines/maia/: lc0(.exe) and maia-1100.pb.gz ... maia-1900.pb.gz.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn dir() -> PathBuf {
    PathBuf::from(crate::engine::engines_dir()).join("maia")
}

fn lc0() -> PathBuf {
    dir().join(if cfg!(windows) { "lc0.exe" } else { "lc0" })
}

fn weights(elo: i32) -> PathBuf {
    dir().join(format!("maia-{}.pb.gz", elo))
}

/// Ratings for which both lc0 and the network are installed.
pub fn available() -> Vec<i32> {
    if !lc0().is_file() {
        return vec![];
    }
    (11..=19).map(|n| n * 100).filter(|e| weights(*e).is_file()).collect()
}

/// `position` is the argument of the UCI position command.
pub fn best_move(elo: i32, position: &str) -> Option<String> {
    let mut cmd = Command::new(lc0());
    cmd.current_dir(dir()).arg(format!("--weights={}", weights(elo).display()));
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // no console window
    }
    let mut child = cmd.spawn().ok()?;
    let mut input = child.stdin.take()?;
    writeln!(input, "uci\nisready\nposition {}\ngo nodes 1", position).ok()?;
    let out = BufReader::new(child.stdout.take()?);
    // a silent engine must not hang the game
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in out.lines().map_while(Result::ok) {
            if let Some(rest) = line.strip_prefix("bestmove ") {
                let _ = tx.send(rest.split_whitespace().next().unwrap_or("").to_string());
                break;
            }
        }
    });
    let best = rx.recv_timeout(std::time::Duration::from_secs(20)).ok();
    let _ = writeln!(input, "quit");
    let _ = child.kill();
    let _ = child.wait();
    best
}
