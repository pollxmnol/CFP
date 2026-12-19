// Native application window (Windows).
//
// The UI is displayed in an embedded WebView2 control that belongs to CFP.exe
// itself. There is no Chrome / Edge window, no address bar, no browser
// extensions — so download managers such as IDM never get a chance to
// intercept the page or the sound files.

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::json;
use tao::dpi::{LogicalPosition, LogicalSize};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::{Icon, WindowBuilder};
use tiny_http::Method;
use wry::{NewWindowResponse, WebContext, WebViewBuilder, WebViewBuilderExtWindows};

use crate::{dispatch, drain_response, sse_data_events, Call};

// The page lives at a private, in-process address. There is no socket behind
// it: WebView2 hands every request straight to `dispatch` below.
const HOME: &str = "http://cfp.localhost/";

enum UserEvent {
    Eval(String),
}

type Streams = Arc<Mutex<HashMap<u64, Arc<AtomicBool>>>>;

pub const WINDOW_TITLE: &str = "CFP";

// Makes the page behave like a desktop program: no text selection (except in
// real input fields), no right-click menu, no drag-and-drop of images/links,
// no pinch / Ctrl+wheel zoom.
const APP_FEEL_JS: &str = r#"
(function () {
  var css = '*,*::before,*::after{-webkit-user-select:none!important;user-select:none!important;-webkit-user-drag:none!important}' +
            'input,textarea,[contenteditable="true"]{-webkit-user-select:text!important;user-select:text!important}' +
            '::selection{background:transparent}input::selection,textarea::selection{background:rgba(90,150,255,.45)}';
  function addStyle() {
    var st = document.createElement('style'); st.textContent = css;
    (document.head || document.documentElement).appendChild(st);
  }
  if (document.head) addStyle(); else document.addEventListener('DOMContentLoaded', addStyle);
  function isField(t) {
    return t && t.closest && t.closest('input,textarea,[contenteditable="true"]');
  }
  // no spell-check squiggles / autofill popups in text fields
  document.addEventListener('focusin', function (e) {
    var t = e.target;
    if (t && t.tagName && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA')) {
      t.setAttribute('spellcheck', 'false'); t.setAttribute('autocomplete', 'off');
    }
  }, true);
  // dropping a file on the window must never navigate away from the app
  window.addEventListener('dragover', function (e) { e.preventDefault(); });
  window.addEventListener('drop', function (e) { e.preventDefault(); });
  document.addEventListener('contextmenu', function (e) { e.preventDefault(); }, true);
  document.addEventListener('selectstart', function (e) { if (!isField(e.target)) e.preventDefault(); }, true);
  document.addEventListener('dragstart', function (e) { if (!isField(e.target)) e.preventDefault(); }, true);
  document.addEventListener('wheel', function (e) { if (e.ctrlKey) e.preventDefault(); }, { passive: false, capture: true });
  document.addEventListener('keydown', function (e) {
    if (e.ctrlKey && (e.key === '+' || e.key === '-' || e.key === '=' || e.key === '0')) e.preventDefault();
    if (e.ctrlKey && (e.key === 'a' || e.key === 'A') && !isField(e.target)) e.preventDefault();
  }, true);
})();

// Live analysis used to be a server-sent-event stream over HTTP. There is no
// HTTP server any more, so EventSource is replaced by a small stand-in that
// talks to CFP over the window's IPC channel (same API: onmessage / onerror /
// close), and engine.js keeps working unchanged.
(function () {
  var streams = {}, next = 1;
  function post(o) { try { window.ipc.postMessage(JSON.stringify(o)); } catch (e) {} }
  function fire(es, type, ev) {
    var h = es['on' + type];
    try { if (h) h.call(es, ev); } catch (e) { console.error(e); }
    (es._l[type] || []).slice().forEach(function (f) { try { f.call(es, ev); } catch (e) { console.error(e); } });
  }
  function ES(url) {
    var self = this;
    this.id = next++; this.readyState = 0;
    this.onmessage = null; this.onerror = null; this.onopen = null;
    this._l = { message: [], error: [], open: [] };
    try { var u = new URL(url, location.href); url = u.pathname + u.search; } catch (e) {}
    this.url = url;
    if (/^\/api\/session/.test(url)) { this.readyState = 1; return; } // keep-alive: not needed with a real window
    streams[this.id] = this;
    post({ t: 'es', id: this.id, url: url });
    setTimeout(function () { if (self.readyState === 0) { self.readyState = 1; fire(self, 'open', { type: 'open' }); } }, 0);
  }
  ES.prototype.addEventListener = function (t, f) { (this._l[t] = this._l[t] || []).push(f); };
  ES.prototype.removeEventListener = function (t, f) { var a = this._l[t] || [], i = a.indexOf(f); if (i >= 0) a.splice(i, 1); };
  ES.prototype.close = function () {
    if (streams[this.id]) { delete streams[this.id]; post({ t: 'esc', id: this.id }); }
    this.readyState = 2;
  };
  ES.CONNECTING = 0; ES.OPEN = 1; ES.CLOSED = 2;
  window.__cfpEs = function (id, kind, data) {
    var es = streams[id]; if (!es) return;
    if (kind === 'msg') fire(es, 'message', { type: 'message', data: data });
    else { delete streams[id]; es.readyState = 2; fire(es, 'error', { type: 'error' }); }
  };
  window.EventSource = ES;
})();
"#;

#[link(name = "user32")]
extern "system" {
    fn FindWindowW(class: *const u16, title: *const u16) -> *mut u8;
    fn ShowWindow(hwnd: *mut u8, cmd: i32) -> i32;
    fn SetForegroundWindow(hwnd: *mut u8) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(attrs: *mut u8, initial_owner: i32, name: *const u16) -> *mut u8;
    fn GetLastError() -> u32;
}

/// True for the first CFP instance; false if another one is already running.
/// (The mutex handle is kept for the lifetime of the process on purpose.)
pub fn acquire_single_instance() -> bool {
    let name: Vec<u16> = "Local\\CFP-SingleInstance"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let h = CreateMutexW(std::ptr::null_mut(), 1, name.as_ptr());
        if h.is_null() {
            return true;
        }
        GetLastError() != 183 // ERROR_ALREADY_EXISTS
    }
}

/// Brings the window of an already running CFP to the front.
pub fn focus_existing() -> bool {
    let t: Vec<u16> = WINDOW_TITLE.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let h = FindWindowW(std::ptr::null(), t.as_ptr());
        if h.is_null() {
            return false;
        }
        ShowWindow(h, 9); // SW_RESTORE
        SetForegroundWindow(h);
        true
    }
}

fn open_external(url: &str) {
    if url.starts_with("http://") || url.starts_with("https://") {
        let mut cmd = std::process::Command::new("rundll32");
        cmd.args(["url.dll,FileProtocolHandler", url]);
        crate::hide_console(&mut cmd);
        let _ = cmd.spawn();
    }
}

fn downloads_dir() -> PathBuf {
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    let d = PathBuf::from(home).join("Downloads");
    if d.is_dir() {
        d
    } else {
        PathBuf::from(crate::user_dir())
    }
}

/// `name.pgn` -> `name.pgn`, or `name (1).pgn` … if it already exists.
fn unique_path(dir: &PathBuf, file: &str) -> PathBuf {
    let first = dir.join(file);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match file.rsplit_once('.') {
        Some((s, e)) => (s.to_string(), format!(".{}", e)),
        None => (file.to_string(), String::new()),
    };
    for i in 1..1000 {
        let p = dir.join(format!("{} ({}){}", stem, i, ext));
        if !p.exists() {
            return p;
        }
    }
    first
}

fn app_icon() -> Option<Icon> {
    // 64x64 RGBA, generated from Icons/cfp.svg at build time (see icon.rgba)
    let raw: &[u8] = include_bytes!("icon.rgba");
    if raw.len() == 64 * 64 * 4 {
        Icon::from_rgba(raw.to_vec(), 64, 64).ok()
    } else {
        None
    }
}

fn eval_es(proxy: &EventLoopProxy<UserEvent>, id: u64, kind: &str, data: &str) {
    let js = format!("window.__cfpEs&&window.__cfpEs({},{},{})", id, json!(kind), json!(data));
    let _ = proxy.send_event(UserEvent::Eval(js));
}

/// Runs a streaming request (live analysis) and forwards every event to the page.
fn pump_stream(id: u64, url: String, stop: Arc<AtomicBool>, proxy: EventLoopProxy<UserEvent>, streams: Streams) {
    let call = Call { method: Method::Get, url, headers: vec![], body: vec![] };
    dispatch(call, |resp| {
        let mut reader = resp.into_reader();
        let mut buf: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 16384];
        'outer: loop {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            match reader.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    for ev in sse_data_events(&mut buf) {
                        if stop.load(Ordering::Relaxed) {
                            break 'outer;
                        }
                        eval_es(&proxy, id, "msg", &ev);
                    }
                }
            }
        }
        // dropping the reader tells the engine to stop searching
        drop(reader);
    });
    let was_open = streams.lock().map(|mut m| m.remove(&id).is_some()).unwrap_or(false);
    if was_open && !stop.load(Ordering::Relaxed) {
        eval_es(&proxy, id, "err", "");
    }
}

/// Opens the window and runs the event loop. Returns `Err` only if the window
/// could not be created (e.g. the WebView2 runtime is missing); once the loop
/// is running it never returns - closing the window quits the whole program.
pub fn run() -> Result<(), String> {
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let streams: Streams = Arc::new(Mutex::new(HashMap::new()));

    // Fit the window to the screen (laptops with 1366x768 etc.) and centre it.
    let (mut w, mut h) = (1480.0_f64, 940.0_f64);
    let mut pos: Option<LogicalPosition<f64>> = None;
    if let Some(m) = event_loop.primary_monitor() {
        let sc = m.scale_factor();
        let sz = m.size();
        let (sw, sh) = (sz.width as f64 / sc, sz.height as f64 / sc);
        w = w.min(sw * 0.94);
        h = h.min(sh * 0.90);
        let mp = m.position();
        let (mx, my) = (mp.x as f64 / sc, mp.y as f64 / sc);
        pos = Some(LogicalPosition::new(mx + (sw - w) / 2.0, my + (sh - h) / 2.0 - 12.0));
    }
    let mut wb = WindowBuilder::new()
        .with_title(WINDOW_TITLE)
        .with_inner_size(LogicalSize::new(w, h))
        .with_min_inner_size(LogicalSize::new(900.0_f64.min(w), 580.0_f64.min(h)))
        .with_window_icon(app_icon());
    if let Some(p) = pos {
        wb = wb.with_position(p);
    }
    let window = wb.build(&event_loop).map_err(|e| e.to_string())?;

    let mut ctx = WebContext::new(Some(PathBuf::from(crate::user_dir()).join("webview")));

    let ipc_streams = streams.clone();
    let ipc_proxy = proxy.clone();

    let webview = WebViewBuilder::new_with_web_context(&mut ctx)
        .with_url(HOME)
        .with_initialization_script(APP_FEEL_JS)
        // same colour as the app background: no white flash while loading
        .with_background_color((15, 17, 21, 255))
        .with_autoplay(true)
        // every request of the page (files and /api/...) is answered by CFP
        // itself, in-process
        .with_asynchronous_custom_protocol("cfp".into(), move |_id, request, responder| {
            std::thread::spawn(move || {
                let method = match request.method().as_str() {
                    "POST" => Method::Post,
                    "HEAD" => Method::Head,
                    _ => Method::Get,
                };
                let url = request
                    .uri()
                    .path_and_query()
                    .map(|p| p.as_str().to_string())
                    .unwrap_or_else(|| "/".to_string());
                let call = Call { method, url, headers: vec![], body: request.body().clone() };
                dispatch(call, move |resp| {
                    let (status, headers, body) = drain_response(resp);
                    let mut b = wry::http::Response::builder().status(status);
                    for (k, v) in headers {
                        match k.to_ascii_lowercase().as_str() {
                            "content-length" | "transfer-encoding" | "connection" | "server" | "date" => {}
                            _ => b = b.header(k, v),
                        }
                    }
                    let out = b.body(Cow::Owned(body)).unwrap_or_else(|_| {
                        wry::http::Response::builder().status(500).body(Cow::Owned(Vec::new())).unwrap()
                    });
                    responder.respond(out);
                });
            });
        })
        // live-analysis streams (see the EventSource stand-in above)
        .with_ipc_handler(move |req: wry::http::Request<String>| {
            let v: serde_json::Value = match serde_json::from_str(req.body()) {
                Ok(v) => v,
                Err(_) => return,
            };
            let id = v["id"].as_u64().unwrap_or(0);
            match v["t"].as_str().unwrap_or("") {
                "es" => {
                    let url = v["url"].as_str().unwrap_or("").to_string();
                    if !url.starts_with("/api/analyze") {
                        eval_es(&ipc_proxy, id, "err", "");
                        return;
                    }
                    let stop = Arc::new(AtomicBool::new(false));
                    if let Ok(mut m) = ipc_streams.lock() {
                        m.insert(id, stop.clone());
                    }
                    let (p, st) = (ipc_proxy.clone(), ipc_streams.clone());
                    std::thread::spawn(move || pump_stream(id, url, stop, p, st));
                }
                "esc" => {
                    if let Ok(mut m) = ipc_streams.lock() {
                        if let Some(f) = m.remove(&id) {
                            f.store(true, Ordering::Relaxed);
                        }
                    }
                }
                _ => {}
            }
        })
        // the app never navigates away: external links open in the system
        // browser, everything else stays inside the window
        .with_navigation_handler(|u| {
            let local = u.starts_with("http://cfp.localhost")
                || u.starts_with("blob:")
                || u.starts_with("data:")
                || u.starts_with("about:");
            if !local {
                open_external(&u);
            }
            local
        })
        .with_new_window_req_handler(|u, _| {
            open_external(&u);
            NewWindowResponse::Deny
        })
        .with_download_started_handler(|_url, path| {
            // PGN export etc.: save straight into the Downloads folder, no
            // browser download bubble.
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "cfp-game.pgn".to_string());
            let dir = downloads_dir();
            *path = unique_path(&dir, &name);
            true
        })
        .with_browser_accelerator_keys(false)
        .with_default_context_menus(false)
        .with_devtools(false)
        .with_hotkeys_zoom(false)
        .build(&window)
        .map_err(|e| e.to_string())?;

    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(UserEvent::Eval(js)) => {
                let _ = webview.evaluate_script(&js);
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => crate::quit(),
            _ => {}
        }
    })
}
