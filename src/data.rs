// Openings & traps (read from the Data folder).

use serde::Serialize;
use std::sync::LazyLock;

use crate::{logf, APP_ROOT};

#[derive(Clone, Debug, Serialize)]
pub struct Opening {
    pub moves: String,
    pub name: String,
    pub fen: String,
    pub count: i32,
    #[serde(rename = "eval")]
    pub eval: f64, // white win % (kept for back-compat)
    #[serde(rename = "whiteWin")]
    pub white_win: f64,
    #[serde(rename = "blackWin")]
    pub black_win: f64,
    pub tag: String,
}

impl Opening {
    pub fn favors_side(&self, side: &str) -> bool {
        match side {
            "white" => self.white_win > self.black_win,
            "black" => self.black_win > self.white_win,
            _ => true,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Trap {
    pub moves: String,
    pub name: String,
    pub variant: String,
    pub fen: String,
    pub side: String,
    pub source: String,
}

pub static OPENINGS: LazyLock<Vec<Opening>> = LazyLock::new(load_openings);
pub static TRAPS: LazyLock<Vec<Trap>> = LazyLock::new(load_traps);

fn data_dir() -> String {
    format!("{}/Data", APP_ROOT.get().cloned().unwrap_or_default())
}

fn scan_lines<F: FnMut(&str)>(name: &str, mut each: F) {
    let path = format!("{}/{}", data_dir(), name);
    let content = match std::fs::read_to_string(&path) {
        Ok(c) => c,
        Err(e) => {
            logf(&format!("data file {}: {}", name, e));
            return;
        }
    };
    for line in content.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        each(line);
    }
}

fn load_openings() -> Vec<Opening> {
    let mut out = Vec::new();
    scan_lines("openings_with_fens.txt", |line| {
        let p: Vec<&str> = line.split('|').collect();
        if p.len() < 3 {
            return;
        }
        let mut o = Opening {
            moves: p[0].trim().to_string(),
            name: p[1].trim().to_string(),
            fen: p[2].trim().to_string(),
            count: 0,
            eval: 0.0,
            white_win: 0.0,
            black_win: 0.0,
            tag: String::new(),
        };
        if p.len() > 3 {
            o.count = p[3].trim().parse().unwrap_or(0);
        }
        if p.len() > 4 {
            o.eval = p[4].trim().parse().unwrap_or(0.0);
            o.white_win = o.eval;
        }
        if p.len() > 5 {
            o.black_win = p[5].trim().parse().unwrap_or(0.0);
        }
        if p.len() > 7 {
            o.tag = p[7].trim().to_string();
        }
        out.push(o);
    });
    out
}

fn load_traps() -> Vec<Trap> {
    let mut out = Vec::new();
    scan_lines("opening_traps_with_fens.txt", |line| {
        let p: Vec<&str> = line.split('|').collect();
        if p.len() < 5 {
            return;
        }
        out.push(Trap {
            moves: p[0].trim().to_string(),
            name: p[1].trim().to_string(),
            variant: p[2].trim().to_string(),
            fen: p[3].trim().to_string(),
            side: p[4].trim().to_string(),
            source: if p.len() > 5 { p[5].trim().to_string() } else { String::new() },
        });
    });
    out
}
