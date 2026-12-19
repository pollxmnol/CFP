// CFP — Chess for PC (Rust)
//
// A tiny local HTTP server that serves the UI and exposes the analysis API.
// On Windows the UI lives in CFP's own native window (embedded WebView2, no
// Chrome/Edge involved); Stockfish is the brain.

// On Windows build a GUI process: no console window pops up next to the app.
// Everything that used to go to stdout goes to User/cfp.log instead.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod archive;
mod chesscom;
mod data;
mod engine;
#[cfg(windows)]
mod window;

use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::Duration;

use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

use engine::{device_tier, engine, engines_dir, find_engines, SearchOpts};

pub const APP_VERSION: &str = "1.5";
const PREFERRED_PORT: u16 = 47615;
const GRACE_EXIT: Duration = Duration::from_secs(6);
const FIRST_CONNECT: Duration = Duration::from_secs(90);
const ENGINE_SLEEP: Duration = Duration::from_secs(5 * 60);

// ---------------------------------------------------------------------------
// globals
// ---------------------------------------------------------------------------

pub static APP_ROOT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
static LOG_PATH: std::sync::LazyLock<parking_lot::Mutex<Option<String>>> =
    std::sync::LazyLock::new(|| parking_lot::Mutex::new(None));
static ALLOWED_HOSTS: std::sync::LazyLock<parking_lot::Mutex<Vec<String>>> =
    std::sync::LazyLock::new(|| parking_lot::Mutex::new(vec![]));
static AUTO_EXIT: AtomicBool = AtomicBool::new(true);

// ---------------------------------------------------------------------------
// small helpers
// ---------------------------------------------------------------------------

pub fn logf(msg: &str) {
    let path = match LOG_PATH.lock().clone() {
        Some(p) => p,
        None => return,
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let _ = std::fs::metadata(&path).map(|m| {
        if m.len() > 256 << 10 {
            let _ = std::fs::write(&path, b"");
        }
    });
    if let Ok(mut f) = std::fs::OpenOptions::new().append(true).create(true).open(&path) {
        let _ = writeln!(f, "{}  {}", fmt_ts(now), msg);
    }
}

fn fmt_ts(secs: u64) -> String {
    // "YYYY-MM-DD HH:MM:SS" (UTC is fine for a log file)
    let (y, m, d) = civil_from_days((secs / 86400) as i64);
    let rem = secs % 86400;
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", y, m, d, rem / 3600, (rem % 3600) / 60, rem % 60)
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn user_dir() -> String {
    let root = APP_ROOT.get().cloned().unwrap_or_default();
    let portable = format!("{}/User", root);
    if std::fs::create_dir_all(&portable).is_ok() {
        let probe = format!("{}/.write-test", portable);
        if std::fs::write(&probe, b"x").is_ok() {
            let _ = std::fs::remove_file(&probe);
            return portable;
        }
    }
    let cache = std::env::var("XDG_CACHE_HOME")
        .ok()
        .map(|d| format!("{}/CFP", d))
        .or_else(|| std::env::var("LOCALAPPDATA").ok().map(|d| format!("{}\\CFP", d)))
        .or_else(|| std::env::var("HOME").ok().map(|d| format!("{}/.cache/CFP", d)))
        .unwrap_or_else(|| ".".into());
    let _ = std::fs::create_dir_all(&cache);
    cache
}

fn find_root(flag_root: &str) -> String {
    let mut cands: Vec<String> = vec![];
    if !flag_root.is_empty() {
        cands.push(flag_root.to_string());
    }
    if let Ok(env) = std::env::var("CFP_ROOT") {
        if !env.is_empty() {
            cands.push(env);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(p) = exe.parent() {
            cands.push(p.to_string_lossy().to_string());
        }
    }
    if let Ok(wd) = std::env::current_dir() {
        cands.push(wd.to_string_lossy().to_string());
    }
    for c in cands {
        if Path::new(&format!("{}/UI/index.html", c)).is_file() {
            // `canonicalize` returns `\\?\C:\...` on Windows, and that prefix
            // rejects the forward slashes used to build child paths, so every
            // folder lookup (engines/, Data/) would silently fail. `absolute`
            // normalises the path without changing its form.
            return std::path::absolute(&c)
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or(c);
        }
    }
    String::new()
}

pub fn max_hash_mb() -> i32 {
    let ram = total_ram_mb();
    if ram <= 0 {
        return 1024;
    }
    (ram / 4).clamp(16, 16384)
}

fn atoi(s: &str) -> i32 {
    s.trim().parse().unwrap_or(0)
}

fn clamp_int(v: i32, lo: i32, hi: i32) -> i32 {
    v.max(lo).min(hi)
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let h = (b[i + 1] as char).to_digit(16);
                let l = (b[i + 2] as char).to_digit(16);
                if let (Some(h), Some(l)) = (h, l) {
                    out.push((h * 16 + l) as u8);
                    i += 3;
                    continue;
                }
                out.push(b[i]);
                i += 1;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn query_map(url: &str) -> HashMap<String, String> {
    let mut m = HashMap::new();
    if let Some(i) = url.find('?') {
        for pair in url[i + 1..].split('&') {
            if pair.is_empty() {
                continue;
            }
            let (k, v) = match pair.find('=') {
                Some(j) => (&pair[..j], &pair[j + 1..]),
                None => (pair, ""),
            };
            m.insert(pct_decode(k), pct_decode(v));
        }
    }
    m
}

fn path_of(url: &str) -> &str {
    match url.find('?') {
        Some(i) => &url[..i],
        None => url,
    }
}

fn qp<'a>(m: &'a HashMap<String, String>, k: &str) -> &'a str {
    m.get(k).map(|s| s.as_str()).unwrap_or("")
}

fn header(k: &str, v: &str) -> Header {
    Header::from_bytes(k.as_bytes(), v.as_bytes()).unwrap()
}

type RBody = Box<dyn Read + Send>;

fn json_res(code: u16, v: &Value) -> Response<RBody> {
    let body = serde_json::to_vec(v).unwrap_or_else(|_| b"{}".to_vec());
    Response::new(
        StatusCode(code),
        vec![
            header("Content-Type", "application/json; charset=utf-8"),
            header("Cache-Control", "no-store"),
        ],
        Box::new(io::Cursor::new(body)) as RBody,
        None,
        None,
    )
}

fn text_res(code: u16, s: &str) -> Response<RBody> {
    Response::new(
        StatusCode(code),
        vec![header("Content-Type", "text/plain; charset=utf-8")],
        Box::new(io::Cursor::new(s.as_bytes().to_vec())) as RBody,
        None,
        None,
    )
}

fn mime_for(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_lowercase();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "m4a" => "audio/mp4",
        "flac" => "audio/flac",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn serve_file(path: &Path, range: Option<&str>, no_cache: bool, etag_in: Option<&str>, gzip_ok: bool) -> Response<RBody> {
    // Pre-compressed copies (`app.js.gz` …) sit next to the source files; they
    // are produced by the release script, so serving them costs nothing here.
    let mut use_path = path.to_path_buf();
    let mut is_gz = false;
    if gzip_ok {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
        if matches!(ext.as_str(), "js" | "mjs" | "css" | "html" | "htm" | "svg" | "json" | "txt") {
            let cand = PathBuf::from(format!("{}.gz", path.to_string_lossy()));
            // only trust the compressed copy when it is at least as new as the source
            let fresh = match (cand.metadata(), path.metadata()) {
                (Ok(g), Ok(src)) => match (g.modified(), src.modified()) {
                    (Ok(a), Ok(b)) => a >= b,
                    _ => true,
                },
                _ => false,
            };
            if fresh {
                use_path = cand;
                is_gz = true;
            }
        }
    }
    let mut f = match std::fs::File::open(&use_path) {
        Ok(f) => f,
        Err(_) => return text_res(404, "not found"),
    };
    let meta = f.metadata().ok();
    let len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
    let mtime = meta
        .as_ref()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let etag = format!("W/\"{:x}-{:x}{}\"", len, mtime, if is_gz { "-gz" } else { "" });
    if let Some(tag) = etag_in {
        let want = etag.trim_start_matches("W/").trim_matches('"');
        if tag.split(',').any(|t| t.trim().trim_start_matches("W/").trim_matches('"') == want) {
            let h = vec![header("ETag", &etag), header("Cache-Control", "no-cache")];
            return Response::new(StatusCode(304), h, Box::new(io::empty()) as RBody, Some(0), None);
        }
    }
    let mut headers = vec![header("Content-Type", mime_for(&path.to_string_lossy()))];
    headers.push(if no_cache {
        header("Cache-Control", "no-cache")
    } else {
        header("Cache-Control", "public, max-age=3600")
    });
    headers.push(header("ETag", &etag));
    headers.push(header("Content-Disposition", "inline"));
    headers.push(header("X-Content-Type-Options", "nosniff"));
    if is_gz {
        headers.push(header("Content-Encoding", "gzip"));
        headers.push(header("Vary", "Accept-Encoding"));
    } else {
        headers.push(header("Accept-Ranges", "bytes"));
    }

    if let Some(r) = range {
        if !is_gz {
            if let Some(rest) = r.trim().strip_prefix("bytes=") {
                let (a, b) = match rest.split_once('-') {
                    Some(x) => x,
                    None => ("", ""),
                };
                let start: u64 = a.trim().parse().unwrap_or(0);
                let end: u64 = if b.trim().is_empty() { len.saturating_sub(1) } else { b.trim().parse().unwrap_or(len.saturating_sub(1)) };
                if start < len && start <= end {
                    let end = end.min(len.saturating_sub(1));
                    let count = end - start + 1;
                    let _ = f.seek(SeekFrom::Start(start));
                    headers.push(header("Content-Range", &format!("bytes {}-{}/{}", start, end, len)));
                    return Response::new(
                        StatusCode(206),
                        headers,
                        Box::new(f.take(count)) as RBody,
                        None,
                        None,
                    );
                }
            }
        }
    }
    Response::new(StatusCode(200), headers, Box::new(f) as RBody, Some(len as usize), None)
}

// ---------------------------------------------------------------------------
// sessions: quit when the window is closed
// ---------------------------------------------------------------------------

struct Sess {
    n: i32,
    ever: bool,
    gen: u64,
}

static SESS: std::sync::LazyLock<parking_lot::Mutex<Sess>> =
    std::sync::LazyLock::new(|| parking_lot::Mutex::new(Sess { n: 0, ever: false, gen: 0 }));

fn quit() {
    logf("quit");
    engine().shutdown();
    std::process::exit(0);
}

fn session_close() {
    let (gen, ever) = {
        let mut s = SESS.lock();
        s.n -= 1;
        let gen = s.gen;
        let ever = s.ever;
        (gen, ever)
    };
    if !AUTO_EXIT.load(Ordering::Relaxed) || !ever {
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(GRACE_EXIT);
        let s = SESS.lock();
        if s.n <= 0 && s.gen == gen {
            drop(s);
            quit();
        }
    });
}

struct ChannelStream {
    rx: Receiver<String>,
    buf: Vec<u8>,
    pos: usize,
    cancel: Arc<AtomicBool>,
    closed: bool,
}

impl Read for ChannelStream {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        loop {
            if self.pos < self.buf.len() {
                let n = (self.buf.len() - self.pos).min(out.len());
                out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
                self.pos += n;
                return Ok(n);
            }
            if self.closed {
                return Ok(0);
            }
            match self.rx.recv() {
                Ok(s) => {
                    self.buf = s.into_bytes();
                    self.pos = 0;
                }
                Err(_) => {
                    self.closed = true;
                    return Ok(0);
                }
            }
        }
    }
}

impl Drop for ChannelStream {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

struct SessionStream {
    first: bool,
    done: bool,
}

impl Read for SessionStream {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.done {
            return Ok(0);
        }
        let s: &[u8] = if !self.first {
            self.first = true;
            b"retry: 1500\n\ndata: hello\n\n"
        } else {
            std::thread::sleep(Duration::from_secs(10));
            b": ping\n\n"
        };
        let n = s.len().min(out.len());
        out[..n].copy_from_slice(&s[..n]);
        Ok(n)
    }
}

impl Drop for SessionStream {
    fn drop(&mut self) {
        session_close();
    }
}

// ---------------------------------------------------------------------------
// FEN validation
// ---------------------------------------------------------------------------

/// Stockfish treats a malformed position as a fatal error and exits, so the
/// cheapest fix is to reject it here and keep the engine alive.
pub fn validate_fen(fen: &str) -> Result<String, ()> {
    let f: Vec<&str> = fen.split_whitespace().collect();
    if f.len() < 2 || f.len() > 6 {
        return Err(());
    }
    let rows: Vec<&str> = f[0].split('/').collect();
    if rows.len() != 8 {
        return Err(());
    }
    let mut kings = 0;
    for r in &rows {
        let mut n = 0;
        for ch in r.chars() {
            if ('1'..='8').contains(&ch) {
                n += ch as i32 - '0' as i32;
            } else if "pnbrqkPNBRQK".contains(ch) {
                n += 1;
                if ch == 'k' || ch == 'K' {
                    kings += 1;
                }
            } else {
                return Err(());
            }
        }
        if n != 8 {
            return Err(());
        }
    }
    if kings != 2 {
        return Err(());
    }
    if f[1] != "w" && f[1] != "b" {
        return Err(());
    }
    let castling = if f.len() > 2 { f[2] } else { "-" };
    if castling != "-" && (castling.is_empty() || castling.len() > 4 || !castling.chars().all(|c| "KQkq".contains(c))) {
        return Err(());
    }
    let ep = if f.len() > 3 { f[3] } else { "-" };
    if ep != "-" {
        let b = ep.as_bytes();
        if b.len() != 2 || !(b'a'..=b'h').contains(&b[0]) || !(b'1'..=b'8').contains(&b[1]) {
            return Err(());
        }
    }
    let half = if f.len() > 4 {
        if f[4].parse::<u32>().is_err() {
            return Err(());
        }
        f[4]
    } else {
        "0"
    };
    let full = if f.len() > 5 {
        match f[5].parse::<u32>() {
            Ok(n) if n >= 1 => f[5],
            _ => return Err(()),
        }
    } else {
        "1"
    };
    Ok(format!("{} {} {} {} {} {}", f[0], f[1], castling, ep, half, full))
}

// ---------------------------------------------------------------------------
// API handlers
// ---------------------------------------------------------------------------

fn handle_status() -> Value {
    let st = engine().status();
    let mut opts = serde_json::Map::new();
    for k in ["Threads", "Hash", "MultiPV", "UCI_Elo"] {
        if let Some(o) = st.options.get(k) {
            opts.insert(k.to_string(), serde_json::to_value(o).unwrap_or(Value::Null));
        }
    }
    json!({
        "app": "CFP",
        "version": APP_VERSION,
        "engineName": st.name,
        "enginePath": st.path,
        "alive": st.alive,
        "starting": st.starting,
        "sleeping": st.sleeping,
        "enginesDir": engines_dir(),
        "options": opts,
        "cpus": engine::num_cpus(),
        "ramMB": total_ram_mb(),
        "maxHash": max_hash_mb(),
        "openings": data::OPENINGS.len(),
        "traps": data::TRAPS.len(),
    })
}

fn handle_engines() -> Value {
    let list: Vec<Value> = find_engines()
        .iter()
        .map(|p| json!({ "path": p, "name": Path::new(p).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default() }))
        .collect();
    json!({ "engines": list, "current": engine().status().path, "dir": engines_dir() })
}

fn handle_bots() -> Value {
    let dir = format!("{}/Bots", APP_ROOT.get().cloned().unwrap_or_default());
    let mut files: Vec<String> = vec![];
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let ext = name.rsplit('.').next().unwrap_or("").to_lowercase();
            if !e.path().is_dir() && matches!(ext.as_str(), "svg" | "png" | "jpg" | "jpeg" | "webp" | "gif") {
                files.push(name);
            }
        }
    }
    files.sort();
    let meta = std::fs::read_to_string(format!("{}/bots.json", dir))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .unwrap_or_else(|| json!({}));
    json!({ "files": files, "meta": meta })
}

fn handle_sounds() -> Value {
    let dir = format!("{}/Sounds", APP_ROOT.get().cloned().unwrap_or_default());
    let mut by_base: HashMap<String, HashMap<String, String>> = HashMap::new();
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            if e.path().is_dir() {
                continue;
            }
            let name = e.file_name().to_string_lossy().to_string();
            let ext = name.rsplit('.').next().unwrap_or("").to_lowercase();
            let base = name
                .rsplit_once('.')
                .map(|(b, _)| b)
                .unwrap_or(&name)
                .to_lowercase();
            by_base.entry(base).or_default().insert(ext, name);
        }
    }
    let mut out = serde_json::Map::new();
    for (base, exts) in by_base {
        for ext in [".wav", ".mp3", ".ogg", ".m4a", ".flac"] {
            if let Some(f) = exts.get(&ext[1..]) {
                out.insert(base.clone(), json!(f));
                break;
            }
        }
    }
    json!({ "files": out })
}

fn handle_openings(params: &HashMap<String, String>) -> Value {
    let q = qp(params, "q").to_lowercase();
    let side = qp(params, "side").to_lowercase();
    let all = qp(params, "all") == "1";
    let mut limit = atoi(qp(params, "limit"));
    if limit <= 0 {
        limit = 60;
    }
    let mut res: Vec<&data::Opening> = vec![];
    for o in data::OPENINGS.iter() {
        if !q.is_empty() && !o.name.to_lowercase().contains(&q) && !o.moves.to_lowercase().starts_with(&q) {
            continue;
        }
        if !o.favors_side(&side) {
            continue;
        }
        res.push(o);
        if !all && res.len() >= limit as usize {
            break;
        }
    }
    json!({ "count": res.len(), "total": data::OPENINGS.len(), "items": res })
}

fn handle_traps(params: &HashMap<String, String>) -> Value {
    let q = qp(params, "q").to_lowercase();
    let side = qp(params, "side").to_lowercase();
    let all = qp(params, "all") == "1";
    let mut limit = atoi(qp(params, "limit"));
    if limit <= 0 {
        limit = 40;
    }
    let mut res: Vec<&data::Trap> = vec![];
    for t in data::TRAPS.iter() {
        if !q.is_empty() && !t.name.to_lowercase().contains(&q) && !t.moves.to_lowercase().contains(&q) {
            continue;
        }
        if !side.is_empty() && side != "all" && t.side.to_lowercase() != side {
            continue;
        }
        res.push(t);
        if !all && res.len() >= limit as usize {
            break;
        }
    }
    json!({ "count": res.len(), "total": data::TRAPS.len(), "items": res })
}

fn body_json(b: &[u8]) -> Value {
    serde_json::from_slice(b).unwrap_or(Value::Null)
}

// ---------------------------------------------------------------------------
// routing
// ---------------------------------------------------------------------------

/// One request, independent of how it arrived (local HTTP server or the
/// native window's own protocol / IPC channel).
pub struct Call {
    pub method: Method,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Call {
    pub fn header(&self, name: &str) -> Option<String> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    }
}

/// HTTP transport (browser fallback / non-Windows): checks that the request
/// really came from our own page, then hands it to `dispatch`.
fn handle_request(mut req: Request) {
    let method = req.method().clone();
    let url = req.url().to_string();
    let mut headers: Vec<(String, String)> = Vec::new();

    // guard: reject requests that did not come from our own page
    {
        let mut host_ok = false;
        let mut host = String::new();
        let mut sec_site = String::new();
        let mut origin = String::new();
        for h in req.headers() {
            let name = h.field.as_str().as_str().to_lowercase();
            let val = h.value.as_str().to_string();
            headers.push((name.clone(), val.clone()));
            match name.as_str() {
                "host" => {
                    host = val.to_lowercase();
                    host_ok = ALLOWED_HOSTS.lock().iter().any(|a| a.to_lowercase() == host);
                }
                "sec-fetch-site" => sec_site = val,
                "origin" => origin = val,
                _ => {}
            }
        }
        let site_ok = sec_site.is_empty() || sec_site == "same-origin" || sec_site == "none";
        let origin_ok = origin.is_empty() || origin.eq_ignore_ascii_case(&format!("http://{}", host));
        if !host_ok || !site_ok || !origin_ok {
            let _ = req.respond(text_res(403, "forbidden"));
            return;
        }
    }
    let mut body = Vec::new();
    if method == Method::Post {
        let _ = req.as_reader().take(4 << 20).read_to_end(&mut body);
    }
    dispatch(Call { method, url, headers, body }, move |r| {
        let _ = req.respond(r);
    });
}

/// Runs one request and passes the answer to `respond` (exactly once).
pub fn dispatch<F: FnOnce(Response<RBody>)>(call: Call, respond: F) {
    let method = call.method.clone();
    let url = call.url.clone();
    let path = path_of(&url).to_string();
    let params = query_map(&url);

    // ---- API ----
    if path == "/api/ping" {
        let _ = respond(json_res(200, &json!({ "app": "CFP", "version": APP_VERSION })));
        return;
    }
    if path == "/api/status" {
        let _ = respond(json_res(200, &handle_status()));
        return;
    }
    if path == "/api/session" {
        {
            let mut s = SESS.lock();
            s.n += 1;
            s.ever = true;
            s.gen += 1;
        }
        let resp = Response::new(
            StatusCode(200),
            vec![
                header("Content-Type", "text/event-stream; charset=utf-8"),
                header("Cache-Control", "no-cache"),
                header("Connection", "close"),
            ],
            Box::new(SessionStream { first: false, done: false }) as RBody,
            None,
            None,
        );
        let _ = respond(resp);
        return;
    }
    if path == "/api/quit" {
        if method != Method::Post {
            let _ = respond(text_res(405, "POST only"));
            return;
        }
        let _ = respond(json_res(200, &json!({ "ok": true })));
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(150));
            quit();
        });
        return;
    }
    if path == "/api/engines" {
        let _ = respond(json_res(200, &handle_engines()));
        return;
    }
    if path == "/api/engine/reload" {
        let p = qp(&params, "path").to_string();
        match engine().load(&p) {
            Ok(st) => {
                let _ = respond(json_res(200, &json!({ "ok": true, "name": st.name, "path": st.path })));
            }
            Err(e) => {
                let _ = respond(json_res(
                    200,
                    &json!({ "ok": false, "error": e.code(), "detail": e.message() }),
                ));
            }
        }
        return;
    }
    if path == "/api/openings" {
        let _ = respond(json_res(200, &handle_openings(&params)));
        return;
    }
    if path == "/api/traps" {
        let _ = respond(json_res(200, &handle_traps(&params)));
        return;
    }
    if path == "/api/bots" {
        let _ = respond(json_res(200, &handle_bots()));
        return;
    }
    if path == "/api/sounds" {
        let _ = respond(json_res(200, &handle_sounds()));
        return;
    }
    if path == "/api/analyze" {
        let fen = {
            let f = qp(&params, "fen");
            if f.is_empty() {
                "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1".to_string()
            } else {
                f.to_string()
            }
        };
        let clean = match validate_fen(&fen) {
            Ok(f) => f,
            Err(_) => {
                let (tx, rx) = channel::<String>();
                let _ = tx.send("data: {\"error\":\"bad_fen\"}\n\n".to_string());
                drop(tx);
                let resp = Response::new(
                    StatusCode(200),
                    vec![
                        header("Content-Type", "text/event-stream; charset=utf-8"),
                        header("Cache-Control", "no-cache"),
                    ],
                    Box::new(ChannelStream { rx, buf: vec![], pos: 0, cancel: Arc::new(AtomicBool::new(false)), closed: false }) as RBody,
                    None,
                    None,
                );
                let _ = respond(resp);
                return;
            }
        };
        let mut depth = clamp_int(atoi(qp(&params, "depth")), 0, 80);
        let movetime = clamp_int(atoi(qp(&params, "movetime")), 0, 3_600_000);
        if depth == 0 && movetime == 0 {
            depth = 20;
        }
        let opts = SearchOpts {
            depth,
            movetime,
            multipv: clamp_int(atoi(qp(&params, "multipv")), 1, 8),
            threads: atoi(qp(&params, "threads")),
            hash: atoi(qp(&params, "hash")),
            syzygy: qp(&params, "syzygy").to_string(),
            elo: 0,
        };
        let (tx, rx) = channel::<String>();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel2 = cancel.clone();
        std::thread::spawn(move || {
            let result = engine().search(&clean, &opts, cancel2.clone(), |i| {
                if let Ok(s) = serde_json::to_string(&json!({ "info": i })) {
                    let _ = tx.send(format!("data: {}\n\n", s));
                }
            });
            match result {
                Ok(best) => {
                    let _ = tx.send(format!("data: {}\n\n", json!({ "bestmove": best, "done": "1" })));
                }
                Err(e) => {
                    if !cancel2.load(Ordering::Relaxed) {
                        logf(&format!("analyze: {}", e.message()));
                        let _ = tx.send(format!("data: {}\n\n", json!({ "error": e.code() })));
                    }
                }
            }
        });
        let resp = Response::new(
            StatusCode(200),
            vec![
                header("Content-Type", "text/event-stream; charset=utf-8"),
                header("Cache-Control", "no-cache"),
                header("Connection", "keep-alive"),
            ],
            Box::new(ChannelStream { rx, buf: vec![], pos: 0, cancel, closed: false }) as RBody,
            None,
            None,
        );
        let _ = respond(resp);
        return;
    }
    if path == "/api/move" {
        let clean = match validate_fen(qp(&params, "fen")) {
            Ok(f) => f,
            Err(_) => {
                let _ = respond(json_res(200, &json!({ "error": "bad_fen" })));
                return;
            }
        };
        let mut depth = clamp_int(atoi(qp(&params, "depth")), 0, 40);
        let movetime = clamp_int(atoi(qp(&params, "movetime")), 0, 60000);
        if depth <= 0 && movetime <= 0 {
            depth = 16;
        }
        let opts = SearchOpts {
            depth,
            movetime,
            multipv: 1,
            threads: atoi(qp(&params, "threads")),
            hash: 0,
            syzygy: String::new(),
            elo: atoi(qp(&params, "elo")),
        };
        let cancel = Arc::new(AtomicBool::new(false));
        match engine().search(&clean, &opts, cancel, |_| {}) {
            Ok(best) => {
                let _ = respond(json_res(200, &json!({ "bestmove": best })));
            }
            Err(e) => {
                logf(&format!("move: {}", e.message()));
                let _ = respond(json_res(200, &json!({ "error": e.code() })));
            }
        }
        return;
    }
    if path == "/api/bench" {
        let mut ms = clamp_int(atoi(qp(&params, "ms")), 500, 5000);
        if qp(&params, "ms").is_empty() {
            ms = 1500;
        }
        let cpus = engine::num_cpus();
        let mut threads = atoi(qp(&params, "threads"));
        if threads <= 0 {
            threads = cpus.min(4);
        }
        match engine().bench(ms, threads) {
            Ok(res) => {
                let nps = res.get("nps").and_then(|v| v.as_u64()).unwrap_or(0);
                let bt = res.get("threads").and_then(|v| v.as_i64()).unwrap_or(1) as i32;
                let ram = total_ram_mb();
                let mut out = res.clone();
                if let Some(o) = out.as_object_mut() {
                    o.insert("ok".into(), json!(true));
                    o.insert("cpus".into(), json!(cpus));
                    o.insert("ramMB".into(), json!(ram));
                    o.insert("tier".into(), json!(device_tier(cpus, ram, nps, bt)));
                }
                let _ = respond(json_res(200, &out));
            }
            Err(e) => {
                logf(&format!("bench: {}", e.message()));
                let _ = respond(json_res(200, &json!({ "ok": false, "error": e.code() })));
            }
        }
        return;
    }

    // ---- chess.com ----
    if path == "/api/chesscom/player" {
        let user = qp(&params, "username").to_string();
        if user.trim().is_empty() {
            let _ = respond(json_res(200, &json!({ "ok": false, "error": "no_username" })));
            return;
        }
        let res = (|| -> Result<Value, chesscom::ApiError> {
            let prof = chesscom::client().profile(&user)?;
            let stats = chesscom::client().stats(&user).unwrap_or_else(|_| json!({}));
            let ratings = json!({
                "rapid": stats.get("chess_rapid").and_then(|v| v.get("last")).cloned(),
                "blitz": stats.get("chess_blitz").and_then(|v| v.get("last")).cloned(),
                "bullet": stats.get("chess_bullet").and_then(|v| v.get("last")).cloned(),
                "daily": stats.get("chess_daily").and_then(|v| v.get("last")).cloned(),
                "puzzle": stats.get("puzzle").cloned(),
            });
            Ok(json!({ "ok": true, "profile": prof, "ratings": ratings }))
        })();
        let body = match res {
            Ok(v) => v,
            Err(e) => json!({ "ok": false, "error": e.code(), "detail": e.message() }),
        };
        let _ = respond(json_res(200, &body));
        return;
    }
    if path == "/api/chesscom/games" {
        let user = qp(&params, "username").to_string();
        if user.trim().is_empty() {
            let _ = respond(json_res(200, &json!({ "ok": false, "error": "no_username" })));
            return;
        }
        let limit = clamp_int(atoi(qp(&params, "limit")), 1, 200) as usize;
        let offset = atoi(qp(&params, "offset")).max(0) as usize;
        let class = {
            let c = qp(&params, "class").to_string();
            if c.is_empty() { "all".to_string() } else { c }
        };
        let result = {
            let r = qp(&params, "result").to_string();
            if r.is_empty() { "all".to_string() } else { r }
        };
        let body = match chesscom::client().games(&user, limit, offset, &class, &result) {
            Ok(v) => v,
            Err(e) => json!({ "ok": false, "error": e.code(), "detail": e.message() }),
        };
        let _ = respond(json_res(200, &body));
        return;
    }

    if path == "/api/chesscom/live" {
        let user = qp(&params, "username").to_string();
        let clean = user.trim().trim_start_matches('@').to_string();
        if clean.is_empty() {
            let _ = respond(json_res(200, &json!({ "ok": false, "error": "no_username" })));
            return;
        }
        if clean.len() > 40 || !clean.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            let _ = respond(json_res(200, &json!({ "ok": false, "error": "not_found" })));
            return;
        }
        let body = match chesscom::client().live(&clean) {
            Ok(v) => v,
            Err(e) => json!({ "ok": false, "error": e.code(), "detail": e.message() }),
        };
        let _ = respond(json_res(200, &body));
        return;
    }

    // ---- archive ----
    if path == "/api/archive/list" {
        let player = qp(&params, "player").to_string();
        let _ = respond(json_res(200, &archive::list(&player)));
        return;
    }
    if path == "/api/archive/game" {
        let id = qp(&params, "id").to_string();
        let body = match archive::get(&id) {
            Some(g) => json!({ "ok": true, "game": g }),
            None => json!({ "ok": false, "error": "not_found" }),
        };
        let _ = respond(json_res(200, &body));
        return;
    }
    if path == "/api/archive/save" && method == Method::Post {
        let body = body_json(&call.body);
        let out = match archive::save(body) {
            Ok(v) => v,
            Err(e) => json!({ "ok": false, "error": e }),
        };
        let _ = respond(json_res(200, &out));
        return;
    }
    if path == "/api/archive/delete" && method == Method::Post {
        let body = body_json(&call.body);
        let id = body.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let _ = respond(json_res(200, &archive::delete(&id)));
        return;
    }

    // ---- static files ----
    if method != Method::Get && method != Method::Head {
        let _ = respond(text_res(405, "method not allowed"));
        return;
    }
    let root = APP_ROOT.get().cloned().unwrap_or_default();
    let mut rel = path.trim_start_matches('/').to_string();
    if rel.is_empty() {
        rel = "index.html".into();
    }
    let (base, no_cache, rel) = if let Some(rest) = rel.strip_prefix("Bots/") {
        (format!("{}/Bots", root), true, rest.to_string())
    } else if let Some(rest) = rel.strip_prefix("Icons/") {
        (format!("{}/Icons", root), true, rest.to_string())
    } else if let Some(rest) = rel.strip_prefix("Pieces/") {
        (format!("{}/Pieces", root), true, rest.to_string())
    } else if let Some(rest) = rel.strip_prefix("Sounds/") {
        (format!("{}/Sounds", root), true, rest.to_string())
    } else {
        (format!("{}/UI", root), true, rel.clone())
    };
    if rel.contains("..") {
        let _ = respond(text_res(403, "forbidden"));
        return;
    }
    let mut full = PathBuf::from(&base).join(&rel);
    if full.is_dir() {
        full = full.join("index.html");
    }
    let hdr = |name: &str| -> Option<String> { call.header(name) };
    let range = hdr("range");
    let etag_in = hdr("if-none-match");
    let gzip_ok = hdr("accept-encoding").map(|v| v.to_lowercase().contains("gzip")).unwrap_or(false);
    let resp = serve_file(&full, range.as_deref(), no_cache, etag_in.as_deref(), gzip_ok);
    let _ = respond(resp);
}

// ---------------------------------------------------------------------------
// platform bits
// ---------------------------------------------------------------------------

#[cfg(windows)]
pub fn hide_console(cmd: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
    cmd.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
}

#[cfg(not(windows))]
pub fn hide_console(_cmd: &mut std::process::Command) {}

#[cfg(windows)]
pub fn open_browser(url: &str) {
    let pf = std::env::var("ProgramFiles").unwrap_or_default();
    let pf86 = std::env::var("ProgramFiles(x86)").unwrap_or_default();
    let local = std::env::var("LocalAppData").unwrap_or_default();
    let candidates = [
        format!("{}\\Google\\Chrome\\Application\\chrome.exe", pf),
        format!("{}\\Google\\Chrome\\Application\\chrome.exe", pf86),
        format!("{}\\Google\\Chrome\\Application\\chrome.exe", local),
        format!("{}\\Microsoft\\Edge\\Application\\msedge.exe", pf86),
        format!("{}\\Microsoft\\Edge\\Application\\msedge.exe", pf),
    ];
    for c in candidates.iter() {
        if Path::new(c).is_file() {
            let mut cmd = std::process::Command::new(c);
            cmd.args([format!("--app={}", url), "--window-size=1560,1000".into(), "--disable-extensions".into()]);
            hide_console(&mut cmd);
            if cmd.spawn().is_ok() {
                return;
            }
        }
    }
    let mut cmd = std::process::Command::new("rundll32");
    cmd.args(["url.dll,FileProtocolHandler", url]);
    let _ = cmd.spawn();
}

#[cfg(not(windows))]
pub fn open_browser(url: &str) {
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

#[cfg(windows)]
pub fn total_ram_mb() -> i32 {
    #[repr(C)]
    struct MemoryStatusEx {
        length: u32,
        memory_load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page_file: u64,
        avail_page_file: u64,
        total_virtual: u64,
        avail_virtual: u64,
        avail_extended_virtual: u64,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(lp: *mut MemoryStatusEx) -> i32;
    }
    let mut ms = MemoryStatusEx {
        length: std::mem::size_of::<MemoryStatusEx>() as u32,
        memory_load: 0,
        total_phys: 0,
        avail_phys: 0,
        total_page_file: 0,
        avail_page_file: 0,
        total_virtual: 0,
        avail_virtual: 0,
        avail_extended_virtual: 0,
    };
    let ok = unsafe { GlobalMemoryStatusEx(&mut ms) };
    if ok == 0 {
        0
    } else {
        (ms.total_phys / (1024 * 1024)) as i32
    }
}

#[cfg(not(windows))]
pub fn total_ram_mb() -> i32 {
    let txt = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    for line in txt.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            if let Some(kb) = rest.split_whitespace().next() {
                return kb.parse::<i32>().unwrap_or(0) / 1024;
            }
        }
    }
    0
}

#[cfg(windows)]
pub fn show_error(title: &str, msg: &str) {
    let t: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let m: Vec<u16> = msg.encode_utf16().chain(std::iter::once(0)).collect();
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hwnd: *mut u8, text: *const u16, caption: *const u16, utype: u32) -> i32;
    }
    unsafe {
        MessageBoxW(std::ptr::null_mut(), m.as_ptr(), t.as_ptr(), 0x10);
    }
}

#[cfg(not(windows))]
pub fn show_error(title: &str, msg: &str) {
    eprintln!("{}: {}", title, msg);
}

// ---------------------------------------------------------------------------
// main
// ---------------------------------------------------------------------------

static BG_STARTED: AtomicBool = AtomicBool::new(false);

/// Engine pre-load, data warm-up and the idle "give memory back" timer.
fn start_background() {
    if BG_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    engine().preload();
    // touch the data files in the background so /api/status can report counts
    std::thread::spawn(|| {
        let _ = data::OPENINGS.len();
        let _ = data::TRAPS.len();
    });
    // give memory back when nobody has used the engine for a while
    let sleep_after = match std::env::var("CFP_SLEEP_SECONDS") {
        Ok(v) => v.parse::<u64>().map(Duration::from_secs).unwrap_or(ENGINE_SLEEP),
        Err(_) => ENGINE_SLEEP,
    };
    if sleep_after.as_secs() > 0 {
        let every = (sleep_after.as_secs() / 2).clamp(1, 30);
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(every));
            engine().sleep_if_idle(sleep_after);
        });
    }
}

/// Reads a whole response: (status, headers, body).
pub fn drain_response(resp: Response<RBody>) -> (u16, Vec<(String, String)>, Vec<u8>) {
    let status = resp.status_code().0;
    let headers: Vec<(String, String)> = resp
        .headers()
        .iter()
        .map(|h| (h.field.as_str().as_str().to_string(), h.value.as_str().to_string()))
        .collect();
    let mut body = Vec::new();
    let _ = resp.into_reader().read_to_end(&mut body);
    (status, headers, body)
}

/// Pulls the complete server-sent events out of `buf` and returns their data
/// payloads; an unfinished event stays in `buf`.
pub fn sse_data_events(buf: &mut Vec<u8>) -> Vec<String> {
    let mut out = Vec::new();
    loop {
        let pos = match buf.windows(2).position(|w| w == b"\n\n") {
            Some(p) => p,
            None => break,
        };
        let block: Vec<u8> = buf.drain(..pos + 2).collect();
        let text = String::from_utf8_lossy(&block);
        let mut data: Vec<&str> = Vec::new();
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("data:") {
                data.push(rest.strip_prefix(' ').unwrap_or(rest));
            }
        }
        if !data.is_empty() {
            out.push(data.join("\n"));
        }
    }
    out
}

fn existing_instance(addr: &str) -> bool {
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_millis(800)).build();
    match agent.get(&format!("http://{}/api/ping", addr)).call() {
        Ok(resp) => resp
            .into_json::<Value>()
            .ok()
            .and_then(|v| v.get("app").and_then(|a| a.as_str()).map(|s| s == "CFP"))
            .unwrap_or(false),
        Err(_) => false,
    }
}

fn main() {
    let mut root_flag = String::new();
    let mut port_flag = String::new();
    let mut no_browser = false;
    let mut keep_alive = false;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].clone();
        let (k, v) = match a.split_once('=') {
            Some((k, v)) => (k.to_string(), v.to_string()),
            None => (a.clone(), String::new()),
        };
        let key = k.trim_start_matches('-');
        match key {
            "root" => {
                if v.is_empty() && i + 1 < args.len() {
                    i += 1;
                    root_flag = args[i].clone();
                } else {
                    root_flag = v;
                }
            }
            "port" => {
                if v.is_empty() && i + 1 < args.len() {
                    i += 1;
                    port_flag = args[i].clone();
                } else {
                    port_flag = v;
                }
            }
            "no-browser" => no_browser = true,
            "keep-alive" => keep_alive = true,
            _ => {}
        }
        i += 1;
    }

    let root = find_root(&root_flag);
    if root.is_empty() {
        show_error(
            "CFP",
            "The 'UI' folder was not found next to CFP.exe.\n\nKeep CFP.exe together with its folders (UI, Bots, Icons, Pieces, Sounds, Data, engines).",
        );
        std::process::exit(1);
    }
    let _ = APP_ROOT.set(root.clone());
    *LOG_PATH.lock() = Some(format!("{}/cfp.log", user_dir()));
    AUTO_EXIT.store(!keep_alive, Ordering::Relaxed);
    logf(&format!("CFP {} starting, root={}", APP_VERSION, root));

    // Windows: the window talks to CFP directly (custom protocol + IPC). No
    // local web server, no port, no address — nothing a browser or a download
    // manager could ever see. The HTTP server below is only the fallback for
    // machines without the WebView2 runtime.
    #[cfg(windows)]
    {
        if !no_browser {
            if !window::acquire_single_instance() {
                window::focus_existing();
                return;
            }
            start_background();
            logf("native window mode (no local server)");
            if let Err(e) = window::run() {
                logf(&format!("native window failed: {} - falling back to the browser", e));
            }
        }
    }

    // choose the address: our fixed port, else any free one
    let want = if port_flag.is_empty() {
        PREFERRED_PORT.to_string()
    } else {
        port_flag.clone()
    };
    let bound = match Server::http(("127.0.0.1", want.parse::<u16>().unwrap_or(PREFERRED_PORT))) {
        Ok(s) => s,
        Err(_) => {
            if existing_instance(&format!("127.0.0.1:{}", want)) && !no_browser {
                #[cfg(windows)]
                {
                    if !window::focus_existing() {
                        open_browser(&format!("http://127.0.0.1:{}/", want));
                    }
                }
                #[cfg(not(windows))]
                open_browser(&format!("http://127.0.0.1:{}/", want));
                return;
            }
            match Server::http(("127.0.0.1", 0)) {
                Ok(s) => s,
                Err(e) => {
                    show_error("CFP", &format!("Cannot open a local port: {}", e));
                    std::process::exit(1);
                }
            }
        }
    };
    let addr = bound.server_addr().to_string();
    let port = addr.rsplit(':').next().unwrap_or("0").to_string();
    {
        let mut hosts = ALLOWED_HOSTS.lock();
        for h in ["127.0.0.1", "localhost", "[::1]"] {
            hosts.push(format!("{}:{}", h, port));
        }
    }
    let url = format!("http://127.0.0.1:{}/", port);

    start_background();
    // quit if the window never showed up
    if !keep_alive {
        std::thread::spawn(|| {
            std::thread::sleep(FIRST_CONNECT);
            let ever = SESS.lock().ever;
            if !ever {
                quit();
            }
        });
    }

    logf(&format!("running at {}", url));
    #[cfg(not(windows))]
    println!("CFP running at {}", url);
    // One thread per request, like net/http: a long-lived event stream (the
    // session that keeps the app alive, or a running search) must never be
    // able to starve the requests that load the page.
    let server = Arc::new(bound);

    // Windows fallback (no WebView2): serve in the background and open an
    // app-mode browser window.
    #[cfg(windows)]
    {
        if !no_browser {
            let srv = server.clone();
            std::thread::spawn(move || serve_loop(srv));
            open_browser(&url);
            loop {
                std::thread::sleep(Duration::from_secs(3600));
            }
        }
    }

    #[cfg(not(windows))]
    {
        if !no_browser {
            open_browser(&url);
        }
    }
    serve_loop(server);
}

fn serve_loop(server: Arc<Server>) {
    loop {
        match server.recv() {
            Ok(req) => {
                std::thread::spawn(move || {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handle_request(req)));
                });
            }
            Err(_) => break,
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    fn get(url: &str) -> (u16, Vec<(String, String)>, Vec<u8>) {
        let (tx, rx) = channel();
        dispatch(Call { method: Method::Get, url: url.into(), headers: vec![], body: vec![] }, move |r| {
            let _ = tx.send(drain_response(r));
        });
        rx.recv().unwrap()
    }

    #[test]
    fn dispatch_answers_api_without_any_socket() {
        let (st, _, body) = get("/api/ping");
        assert_eq!(st, 200);
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["app"], "CFP");
    }

    #[test]
    fn dispatch_streams_analyze_errors_as_sse() {
        let (st, hdrs, body) = get("/api/analyze?fen=nonsense");
        assert_eq!(st, 200);
        assert!(hdrs.iter().any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v.contains("event-stream")));
        let mut buf = body;
        let ev = sse_data_events(&mut buf);
        assert_eq!(ev, vec![r#"{"error":"bad_fen"}"#.to_string()]);
    }

    #[test]
    fn dispatch_serves_app_files_in_process() {
        let _ = APP_ROOT.set(env!("CARGO_MANIFEST_DIR").to_string());
        let (st, h, body) = get("/");
        assert_eq!(st, 200);
        assert!(h.iter().any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v.starts_with("text/html")));
        assert!(String::from_utf8_lossy(&body).contains("<script"));
        let (st, h, _) = get("/app.js");
        assert_eq!(st, 200);
        assert!(h.iter().any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v.contains("javascript")));
        assert!(!h.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-encoding")), "must be sent uncompressed");
        let wav = std::fs::read_dir("Sounds").unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_string()).find(|n| n.ends_with(".wav")).unwrap();
        let (st, h, body) = get(&format!("/Sounds/{}", wav));
        assert_eq!(st, 200);
        assert!(!body.is_empty());
        assert!(h.iter().any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v == "audio/wav"));
        assert_eq!(get("/UI/../Cargo.toml").0, 403);
        assert_eq!(get("/nope.txt").0, 404);
    }

    /// Needs a real Stockfish in ./engines (run with --ignored).
    #[test]
    #[ignore]
    fn analyze_streams_events_from_a_real_engine() {
        let _ = APP_ROOT.set(env!("CARGO_MANIFEST_DIR").to_string());
        let (tx, rx) = channel();
        let call = Call {
            method: Method::Get,
            url: "/api/analyze?fen=rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR%20w%20KQkq%20-%200%201&depth=10&multipv=2".into(),
            headers: vec![],
            body: vec![],
        };
        std::thread::spawn(move || {
            dispatch(call, move |resp| {
                let mut r = resp.into_reader();
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    match r.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            buf.extend_from_slice(&chunk[..n]);
                            for ev in sse_data_events(&mut buf) {
                                let _ = tx.send(ev);
                            }
                        }
                    }
                }
            });
        });
        let mut infos = 0;
        let mut best = None;
        while let Ok(ev) = rx.recv_timeout(Duration::from_secs(60)) {
            let v: Value = serde_json::from_str(&ev).unwrap();
            if v.get("info").is_some() {
                infos += 1;
            }
            if v.get("done").is_some() {
                best = v["bestmove"].as_str().map(|s| s.to_string());
                break;
            }
        }
        println!("infos={} best={:?}", infos, best);
        assert!(infos > 0, "no info events streamed");
        assert!(best.is_some(), "no bestmove");
    }

    #[test]
    fn sse_parser_keeps_partial_events() {
        let mut b = b"data: {\"a\":1}\n\n: ping\n\ndata: {\"b\"".to_vec();
        let ev = sse_data_events(&mut b);
        assert_eq!(ev, vec![r#"{"a":1}"#.to_string()]);
        assert_eq!(b, b"data: {\"b\"".to_vec());
        b.extend_from_slice(b":2}\n\n");
        assert_eq!(sse_data_events(&mut b), vec![r#"{"b":2}"#.to_string()]);
    }

    #[test]
    fn fen_accepts_a_complete_position() {
        let f = validate_fen("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1").unwrap();
        assert_eq!(f, "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1");
    }

    #[test]
    fn fen_fills_missing_tail_fields() {
        let f = validate_fen("8/8/8/8/8/8/4k3/4K3 b").unwrap();
        assert_eq!(f, "8/8/8/8/8/8/4k3/4K3 b - - 0 1");
    }

    #[test]
    fn fen_rejects_broken_positions() {
        for bad in [
            "",
            "not a fen",
            "8/8/8/8/8/8/8/8 w - - 0 1",              // no kings
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR x KQkq - 0 1", // bad side
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP w KQkq - 0 1",           // 7 rows
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNX w - - 0 1",     // bad piece
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq z9 0 1", // bad en-passant
        ] {
            assert!(validate_fen(bad).is_err(), "should reject {bad:?}");
        }
    }

    #[test]
    fn pct_decode_handles_utf8_and_plus() {
        assert_eq!(pct_decode("Magnus%20Carlsen"), "Magnus Carlsen");
        assert_eq!(pct_decode("a+b"), "a b");
        assert_eq!(pct_decode("%D8%A7"), "ا");
    }

    #[test]
    fn query_map_parses_pairs() {
        let m = query_map("/api/x?fen=abc%2Fdef&depth=12&empty=");
        assert_eq!(m.get("fen").unwrap(), "abc/def");
        assert_eq!(m.get("depth").unwrap(), "12");
        assert_eq!(m.get("empty").unwrap(), "");
    }
}
