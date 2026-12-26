// UCI engine manager (port of the original Go engine.go design).
//
// One Stockfish process is shared by the whole UI. The engine state lives
// behind a Mutex which is held for as long as somebody talks to the process
// (start / stop / search / benchmark), so a second request simply waits its
// turn. stdout is drained by a reader thread into a channel, so every wait
// can have a timeout and a hung engine can never freeze the program.

use serde::Serialize;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use parking_lot::Mutex;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use crate::{hide_console, logf, max_hash_mb, APP_ROOT};

#[derive(Clone, Debug, Serialize, Default)]
pub struct UciOption {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(rename = "def")]
    pub default: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<i32>,
    #[serde(skip)]
    pub has_range: bool,
}

#[derive(Clone, Debug, Default)]
pub struct SearchOpts {
    pub depth: i32,
    pub multipv: i32,
    pub threads: i32,
    pub hash: i32,
    pub syzygy: String,
    pub elo: i32,
    pub movetime: i32,
}

#[derive(Clone, Debug, Serialize, Default)]
pub struct Info {
    pub depth: i32,
    pub seldepth: i32,
    pub multipv: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cp: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mate: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wdl: Option<Vec<i32>>,
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub nodes: u64,
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub nps: u64,
    #[serde(skip_serializing_if = "is_zero_i32")]
    pub time: i32,
    pub pv: Vec<String>,
    #[serde(skip_serializing_if = "is_zero_i32")]
    pub tbhits: i32,
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}
fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}

#[derive(Clone, Debug, Serialize, Default)]
pub struct EngineStatus {
    #[serde(rename = "engineName")]
    pub name: String,
    #[serde(rename = "enginePath")]
    pub path: String,
    pub alive: bool,
    pub starting: bool,
    pub sleeping: bool,
    pub options: HashMap<String, UciOption>,
}

#[derive(Debug, Clone)]
pub enum EngineError {
    NoEngine,
    BadPosition,
    Down(String),
}

impl EngineError {
    pub fn message(&self) -> String {
        match self {
            EngineError::NoEngine => "no UCI engine found in the engines folder".into(),
            EngineError::BadPosition => "position not supported by the engine".into(),
            EngineError::Down(s) => s.clone(),
        }
    }
}

struct EngineState {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    rx: Option<Receiver<String>>,
    cur: HashMap<String, String>,
    last_use: Instant,

    // snapshot for /api/status
    name: String,
    path: String,
    alive: bool,
    starting: bool,
    sleeping: bool,
    options: HashMap<String, UciOption>,
}

pub struct Engine {
    inner: Mutex<EngineState>,
    fails: Mutex<HashMap<String, i32>>,
}

pub static ENGINE: LazyLock<Engine> = LazyLock::new(|| Engine {
    inner: Mutex::new(EngineState {
        child: None,
        stdin: None,
        rx: None,
        cur: HashMap::new(),
        last_use: Instant::now(),
        name: String::new(),
        path: String::new(),
        alive: false,
        starting: false,
        sleeping: false,
        options: HashMap::new(),
    }),
    fails: Mutex::new(HashMap::new()),
});

pub fn engine() -> &'static Engine {
    &ENGINE
}

pub fn engines_dir() -> String {
    format!("{}/engines", APP_ROOT.get().cloned().unwrap_or_default())
}

pub fn find_engines() -> Vec<String> {
    let root = APP_ROOT.get().cloned().unwrap_or_default();
    let names: Vec<&str> = if cfg!(windows) {
        vec![
            "stockfish.exe",
            "stockfish-fallback.exe",
            "sf.exe",
            "stockfish-windows-x86-64-universal.exe",
            "stockfish-windows-x86-64-sse41-popcnt.exe",
        ]
    } else {
        vec![
            "stockfish",
            "stockfish-fallback",
            "sf",
            "stockfish-linux-x86-64-universal",
            "stockfish.exe",
        ]
    };
    let mut out: Vec<String> = Vec::new();
    let add = |p: String, out: &mut Vec<String>| {
        if !out.contains(&p) && std::fs::metadata(&p).map(|m| !m.is_dir()).unwrap_or(false) {
            out.push(p);
        }
    };
    for d in [engines_dir(), format!("{}/engine", root), root.clone()] {
        for n in &names {
            add(format!("{}/{}", d, n), &mut out);
        }
    }
    // any other UCI engine the user dropped into engines/
    if let Ok(rd) = std::fs::read_dir(engines_dir()) {
        let mut extra: Vec<String> = vec![];
        for e in rd.flatten() {
            if e.path().is_dir() {
                continue;
            }
            let p = e.path().to_string_lossy().to_string();
            let ok = if cfg!(windows) {
                p.to_lowercase().ends_with(".exe")
            } else {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    e.metadata().map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false)
                }
                #[cfg(not(unix))]
                {
                    false
                }
            };
            if ok {
                extra.push(p);
            }
        }
        extra.sort();
        for p in extra {
            add(p, &mut out);
        }
    }
    if let Ok(p) = which("stockfish") {
        add(p, &mut out);
    }
    // the variant engine also plays normal chess; last, so it is never the default
    // while another engine is there
    add(crate::fairy::path().to_string_lossy().to_string(), &mut out);
    out
}

fn which(name: &str) -> Result<String, ()> {
    let path = std::env::var("PATH").map_err(|_| ())?;
    let sep = if cfg!(windows) { ';' } else { ':' };
    for d in path.split(sep) {
        let p = PathBuf::from(d).join(name);
        if p.is_file() {
            return Ok(p.to_string_lossy().to_string());
        }
    }
    Err(())
}

fn parse_option(line: &str) -> Option<(String, UciOption)> {
    let rest = line.strip_prefix("option name ")?;
    let i = rest.find(" type ")?;
    if i == 0 {
        return None;
    }
    let name = rest[..i].to_string();
    let f: Vec<&str> = rest[i + 6..].split_whitespace().collect();
    if f.is_empty() {
        return None;
    }
    let mut o = UciOption {
        kind: f[0].to_string(),
        default: String::new(),
        min: None,
        max: None,
        has_range: false,
    };
    let mut j = 1;
    while j < f.len() {
        match f[j] {
            "default" => {
                let mut parts: Vec<&str> = vec![];
                while j + 1 < f.len() && !matches!(f[j + 1], "min" | "max" | "var") {
                    parts.push(f[j + 1]);
                    j += 1;
                }
                o.default = parts.join(" ");
            }
            "min" => {
                if j + 1 < f.len() {
                    o.min = f[j + 1].parse().ok();
                    o.has_range = true;
                    j += 1;
                }
            }
            "max" => {
                if j + 1 < f.len() {
                    o.max = f[j + 1].parse().ok();
                    o.has_range = true;
                    j += 1;
                }
            }
            _ => {}
        }
        j += 1;
    }
    Some((name, o))
}

fn parse_info(line: &str) -> Option<Info> {
    if !line.starts_with("info ") {
        return None;
    }
    let f: Vec<&str> = line.split_whitespace().collect();
    let mut inf = Info { multipv: 1, ..Default::default() };
    let mut has_pv = false;
    let mut i = 1;
    while i < f.len() {
        match f[i] {
            // a provisional score must not stand in for the exact one
            "lowerbound" | "upperbound" => return None,
            "depth" if i + 1 < f.len() => {
                inf.depth = f[i + 1].parse().unwrap_or(0);
                i += 1;
            }
            "seldepth" if i + 1 < f.len() => {
                inf.seldepth = f[i + 1].parse().unwrap_or(0);
                i += 1;
            }
            "multipv" if i + 1 < f.len() => {
                inf.multipv = f[i + 1].parse().unwrap_or(1);
                i += 1;
            }
            "nodes" if i + 1 < f.len() => {
                inf.nodes = f[i + 1].parse().unwrap_or(0);
                i += 1;
            }
            "nps" if i + 1 < f.len() => {
                inf.nps = f[i + 1].parse().unwrap_or(0);
                i += 1;
            }
            "time" if i + 1 < f.len() => {
                inf.time = f[i + 1].parse().unwrap_or(0);
                i += 1;
            }
            "tbhits" if i + 1 < f.len() => {
                inf.tbhits = f[i + 1].parse().unwrap_or(0);
                i += 1;
            }
            "score" if i + 2 < f.len() => {
                match f[i + 1] {
                    "cp" => inf.cp = f[i + 2].parse().ok(),
                    "mate" => inf.mate = f[i + 2].parse().ok(),
                    _ => {}
                }
                i += 2;
            }
            "wdl" if i + 3 < f.len() => {
                inf.wdl = Some(vec![
                    f[i + 1].parse::<i32>().unwrap_or(0),
                    f[i + 2].parse::<i32>().unwrap_or(0),
                    f[i + 3].parse::<i32>().unwrap_or(1000),
                ]);
                i += 3;
            }
            "pv" => {
                inf.pv = f[i + 1..].iter().map(|s| s.to_string()).collect();
                has_pv = true;
                break;
            }
            _ => {}
        }
        i += 1;
    }
    if has_pv && !inf.pv.is_empty() {
        Some(inf)
    } else {
        None
    }
}

fn go_command(o: &SearchOpts) -> String {
    let mut parts = vec!["go".to_string()];
    if o.depth > 0 {
        parts.push("depth".into());
        parts.push(o.depth.to_string());
    }
    if o.movetime > 0 {
        parts.push("movetime".into());
        parts.push(o.movetime.to_string());
    }
    if parts.len() == 1 {
        parts.push("depth".into());
        parts.push("18".into());
    }
    parts.join(" ")
}

pub fn clamp_hash(mb: i32) -> i32 {
    let m = max_hash_mb();
    mb.max(1).min(m)
}

pub fn clamp_threads(n: i32) -> i32 {
    let max = num_cpus().min(128);
    n.max(1).min(max)
}

pub fn num_cpus() -> i32 {
    std::thread::available_parallelism().map(|n| n.get() as i32).unwrap_or(4)
}

fn write_line(stdin: &mut Option<ChildStdin>, s: &str) {
    if let Some(si) = stdin.as_mut() {
        let _ = si.write_all(s.as_bytes());
        let _ = si.write_all(b"\n");
        let _ = si.flush();
    }
}

impl Engine {
    pub fn status(&self) -> EngineStatus {
        let st = self.inner.lock();
        EngineStatus {
            name: st.name.clone(),
            path: st.path.clone(),
            alive: st.alive,
            starting: st.starting,
            sleeping: st.sleeping,
            options: st.options.clone(),
        }
    }

    fn set_opt(st: &mut EngineState, name: &str, value: &str) {
        if !st.options.contains_key(name) {
            return;
        }
        if st.cur.get(name).map(|v| v.as_str()) == Some(value) {
            return;
        }
        st.cur.insert(name.to_string(), value.to_string());
        write_line(&mut st.stdin, &format!("setoption name {} value {}", name, value));
    }

    fn stop_locked(st: &mut EngineState) {
        if let Some(mut child) = st.child.take() {
            st.alive = false;
            st.rx = None;
            if let Some(mut si) = st.stdin.take() {
                let _ = si.write_all(b"quit\n");
                let _ = si.flush();
            }
            let deadline = Instant::now() + Duration::from_millis(1500);
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) => {
                        if Instant::now() > deadline {
                            let _ = child.kill();
                            let _ = child.wait();
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Err(_) => break,
                }
            }
        } else {
            st.stdin = None;
            st.rx = None;
            st.alive = false;
        }
    }

    fn start_locked(&self, st: &mut EngineState, path: &str) -> Result<(), String> {
        Self::stop_locked(st);
        st.starting = true;
        let res = self.start_inner(st, path);
        st.starting = false;
        res
    }

    fn start_inner(&self, st: &mut EngineState, path: &str) -> Result<(), String> {
        let dir = PathBuf::from(path).parent().map(|p| p.to_path_buf());
        let mut cmd = Command::new(path);
        if let Some(d) = dir {
            cmd.current_dir(d);
        }
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        hide_console(&mut cmd);
        let mut child = cmd.spawn().map_err(|e| format!("spawn failed: {}", e))?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let (tx, rx) = channel::<String>();
        std::thread::spawn(move || {
            let rd = BufReader::new(stdout);
            for line in rd.lines() {
                match line {
                    Ok(s) => {
                        let s = s.trim_end().to_string();
                        if s.is_empty() {
                            continue;
                        }
                        if tx.send(s).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        st.child = Some(child);
        st.stdin = stdin;
        st.rx = Some(rx);
        st.cur.clear();

        write_line(&mut st.stdin, "uci");
        let mut name = String::new();
        let mut opts: HashMap<String, UciOption> = HashMap::new();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                Self::stop_locked(st);
                return Err("engine handshake timeout".into());
            }
            let line = match st.rx.as_ref().unwrap().recv_timeout(remaining.min(Duration::from_millis(500))) {
                Ok(l) => l,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    Self::stop_locked(st);
                    return Err("engine exited during handshake".into());
                }
            };
            if let Some(n) = line.strip_prefix("id name ") {
                name = n.to_string();
            } else if let Some((n, o)) = parse_option(&line) {
                opts.insert(n, o);
            } else if line == "uciok" {
                break;
            }
        }
        if name.is_empty() {
            name = PathBuf::from(path)
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
        }
        st.name = name;
        st.path = path.to_string();
        st.options = opts;
        st.alive = true;
        st.sleeping = false;

        // lightweight defaults; every search applies its own settings on top
        Self::set_opt(st, "UCI_ShowWDL", "true");
        Self::set_opt(st, "Threads", "1");
        Self::set_opt(st, "Hash", &clamp_hash(32).to_string());
        // NUMA pinning is the usual reason a modern Stockfish build dies on
        // virtualised / translated environments, so turn it off when offered.
        Self::set_opt(st, "NumaPolicy", "none");
        if let Err(e) = self.sync_locked(st, Duration::from_secs(20)) {
            Self::stop_locked(st);
            return Err(e);
        }
        st.last_use = Instant::now();
        Ok(())
    }

    fn sync_locked(&self, st: &mut EngineState, timeout: Duration) -> Result<(), String> {
        if st.rx.is_none() || st.stdin.is_none() {
            return Err("engine not started".into());
        }
        write_line(&mut st.stdin, "isready");
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("engine did not answer isready".into());
            }
            let line = match st.rx.as_ref().unwrap().recv_timeout(remaining.min(Duration::from_millis(300))) {
                Ok(l) => l,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Err("engine exited".into()),
            };
            if line.trim() == "readyok" {
                return Ok(());
            }
        }
    }

    fn ensure_locked(&self, st: &mut EngineState) -> Result<(), EngineError> {
        if st.alive && st.child.is_some() {
            return Ok(());
        }
        Self::stop_locked(st);
        let mut cands: Vec<String> = vec![];
        if !st.path.is_empty() {
            cands.push(st.path.clone());
        }
        for p in find_engines() {
            if !cands.contains(&p) {
                cands.push(p);
            }
        }
        if cands.is_empty() {
            return Err(EngineError::NoEngine);
        }
        // if every engine has failed twice, give them all another chance
        if cands.iter().all(|p| *self.fails.lock().get(p).unwrap_or(&0) >= 2) {
            self.fails.lock().clear();
        }
        let mut last: Option<String> = None;
        for p in &cands {
            let n = *self.fails.lock().get(p).unwrap_or(&0);
            if n >= 2 && cands.len() > 1 {
                continue;
            }
            match self.start_locked(st, p) {
                Ok(_) => return Ok(()),
                Err(e) => {
                    logf(&format!("engine {} failed to start: {}", p, e));
                    last = Some(e);
                    *self.fails.lock().entry(p.clone()).or_insert(0) += 1;
                }
            }
        }
        Err(EngineError::Down(last.unwrap_or_else(|| "all engines failed".into())))
    }

    fn mark_dead(&self, st: &mut EngineState) {
        Self::stop_locked(st);
        let p = st.path.clone();
        if !p.is_empty() {
            *self.fails.lock().entry(p).or_insert(0) += 1;
        }
    }

    /// Start the engine in the background so the window can open at once.
    pub fn preload(&'static self) {
        std::thread::spawn(move || {
            let mut st = self.inner.lock();
            if let Err(e) = self.ensure_locked(&mut st) {
                logf(&format!("engine preload: {}", e.message()));
            }
        });
    }

    pub fn load(&'static self, path: &str) -> Result<EngineStatus, EngineError> {
        let mut st = self.inner.lock();
        if path.is_empty() {
            Self::stop_locked(&mut st);
            st.path.clear();
            st.name.clear();
            self.fails.lock().clear();
            st.sleeping = false;
            self.ensure_locked(&mut st)?;
            return Ok(EngineStatus {
                name: st.name.clone(),
                path: st.path.clone(),
                alive: st.alive,
                starting: st.starting,
                sleeping: st.sleeping,
                options: st.options.clone(),
            });
        }
        if !std::path::Path::new(path).is_file() {
            return Err(EngineError::Down(format!("file not found: {}", path)));
        }
        self.fails.lock().remove(path);
        self.start_locked(&mut st, path).map_err(EngineError::Down)?;
        Ok(EngineStatus {
            name: st.name.clone(),
            path: st.path.clone(),
            alive: st.alive,
            starting: st.starting,
            sleeping: st.sleeping,
            options: st.options.clone(),
        })
    }



    pub fn shutdown(&self) {
        if let Some(mut st) = self.inner.try_lock() {
            Self::stop_locked(&mut st);
        }
    }

    fn apply_opts(st: &mut EngineState, o: &SearchOpts) {
        if o.threads > 0 {
            Self::set_opt(st, "Threads", &clamp_threads(o.threads).to_string());
        }
        if o.hash > 0 {
            Self::set_opt(st, "Hash", &clamp_hash(o.hash).to_string());
        }
        // Always apply this option, including an empty value. Otherwise
        // clearing the path in settings leaves Stockfish using the old path.
        Self::set_opt(st, "SyzygyPath", &o.syzygy);
        let mpv = o.multipv.clamp(1, 8);
        Self::set_opt(st, "MultiPV", &mpv.to_string());
        if o.elo > 0 {
            let mut elo = o.elo;
            if let Some(opt) = st.options.get("UCI_Elo") {
                if opt.has_range {
                    if let Some(lo) = opt.min {
                        elo = elo.max(lo);
                    }
                    if let Some(hi) = opt.max {
                        elo = elo.min(hi);
                    }
                }
            }
            Self::set_opt(st, "UCI_LimitStrength", "true");
            Self::set_opt(st, "UCI_Elo", &elo.to_string());
        } else {
            Self::set_opt(st, "UCI_LimitStrength", "false");
        }
    }

    pub fn search(
        &'static self,
        fen: &str,
        o: &SearchOpts,
        cancel: Arc<AtomicBool>,
        mut on_info: impl FnMut(&Info),
    ) -> Result<String, EngineError> {
        let mut st = self.inner.lock();
        if cancel.load(Ordering::Relaxed) {
            return Err(EngineError::Down("cancelled".into()));
        }
        self.ensure_locked(&mut st)?;
        Self::apply_opts(&mut st, o);
        if let Err(_e) = self.sync_locked(&mut st, Duration::from_secs(10)) {
            // the process died while idle: restart it once and retry
            self.mark_dead(&mut st);
            self.ensure_locked(&mut st)?;
            Self::apply_opts(&mut st, o);
            if let Err(e) = self.sync_locked(&mut st, Duration::from_secs(10)) {
                self.mark_dead(&mut st);
                return Err(EngineError::Down(e));
            }
        }
        st.last_use = Instant::now();
        write_line(&mut st.stdin, &format!("position fen {}", fen));
        write_line(&mut st.stdin, &go_command(o));

        let rx = match st.rx.take() {
            Some(r) => r,
            None => return Err(EngineError::Down("engine not started".into())),
        };
        let mut best = String::new();
        let mut sent: std::collections::HashSet<i32> = std::collections::HashSet::new();
        let mut stopped = false;
        let mut stop_deadline: Option<Instant> = None;
        let result: Result<String, EngineError> = loop {
            if !stopped && cancel.load(Ordering::Relaxed) {
                write_line(&mut st.stdin, "stop");
                stopped = true;
                stop_deadline = Some(Instant::now() + Duration::from_secs(5));
            }
            if let Some(dl) = stop_deadline {
                if Instant::now() > dl {
                    st.rx = None;
                    self.mark_dead(&mut st);
                    break Err(EngineError::Down("engine did not stop".into()));
                }
            }
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(line) => {
                    if line.contains("CRITICAL ERROR") {
                        // Stockfish terminates itself on an unsupported/illegal position.
                        Self::stop_locked(&mut st);
                        break Err(EngineError::BadPosition);
                    }
                    if line.starts_with("bestmove") {
                        let fs: Vec<&str> = line.split_whitespace().collect();
                        if fs.len() >= 2 {
                            best = fs[1].to_string();
                        }
                        st.last_use = Instant::now();
                        let p = st.path.clone();
                        self.fails.lock().insert(p, 0);
                        break Ok(best);
                    }
                    if let Some(inf) = parse_info(&line) {
                        let key = inf.depth * 64 + inf.multipv;
                        if sent.insert(key) {
                            on_info(&inf);
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    self.mark_dead(&mut st);
                    break Err(EngineError::Down("engine read error".into()));
                }
            }
        };
        if st.alive {
            st.rx = Some(rx);
        }
        result
    }

    pub fn bench(&'static self, ms: i32, threads: i32) -> Result<serde_json::Value, EngineError> {
        let mut st = self.inner.lock();
        self.ensure_locked(&mut st)?;
        let threads = clamp_threads(threads);
        Self::apply_opts(
            &mut st,
            &SearchOpts { threads, hash: 32, multipv: 1, ..Default::default() },
        );
        write_line(&mut st.stdin, "ucinewgame");
        if let Err(e) = self.sync_locked(&mut st, Duration::from_secs(10)) {
            self.mark_dead(&mut st);
            return Err(EngineError::Down(e));
        }
        st.last_use = Instant::now();
        write_line(&mut st.stdin, "position fen r1bq1rk1/pp2bppp/2n1pn2/2pp4/3P1B2/2PBPN2/PP1N1PPP/R2Q1RK1 w - - 0 9");
        write_line(&mut st.stdin, &format!("go movetime {}", ms));
        let rx = match st.rx.take() {
            Some(r) => r,
            None => return Err(EngineError::Down("engine not started".into())),
        };
        let mut nps: u64 = 0;
        let mut depth: i32 = 0;
        let mut nodes: u64 = 0;
        let mut time: i32 = 0;
        let hard = Instant::now() + Duration::from_millis(ms as u64 + 15000);
        let result: Result<serde_json::Value, EngineError> = loop {
            if Instant::now() > hard {
                st.rx = None;
                self.mark_dead(&mut st);
                break Err(EngineError::Down("benchmark timed out".into()));
            }
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(line) => {
                    if line.starts_with("bestmove") {
                        st.last_use = Instant::now();
                        break Ok(serde_json::json!({
                            "nps": nps, "depth": depth, "nodes": nodes,
                            "threads": threads, "timeMs": time
                        }));
                    }
                    if let Some(inf) = parse_info(&line) {
                        if inf.nps > 0 {
                            nps = inf.nps;
                        }
                        if inf.depth > 0 {
                            depth = inf.depth;
                        }
                        if inf.nodes > 0 {
                            nodes = inf.nodes;
                        }
                        if inf.time > 0 {
                            time = inf.time;
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    self.mark_dead(&mut st);
                    break Err(EngineError::Down("engine read error".into()));
                }
            }
        };
        if st.alive {
            st.rx = Some(rx);
        }
        result
    }
}

pub fn device_tier(cpus: i32, ram_mb: i32, nps: u64, bench_threads: i32) -> &'static str {
    let bt = bench_threads.max(1) as f64;
    let per_thread = nps as f64 / bt;
    let eff = cpus.min(4) as f64;
    let capacity = per_thread * eff;
    if cpus <= 2 || (ram_mb > 0 && ram_mb < 4096) || capacity < 1.5e6 {
        "low"
    } else if capacity >= 5e6 && cpus >= 6 && (ram_mb == 0 || ram_mb >= 12288) {
        "high"
    } else {
        "mid"
    }
}
