// Headless test harness (feature "shot"): runs the real UI with a software
// renderer, replays a script of clicks/moves and saves screenshots.

use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{EventLoopProxy, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, PhysicalSize};

use crate::app::with_app;
use crate::{create_app, MainWindow};

type Job = Box<dyn FnOnce() + Send>;
static QUEUE: Mutex<VecDeque<Job>> = Mutex::new(VecDeque::new());

struct Proxy;
impl EventLoopProxy for Proxy {
    fn quit_event_loop(&self) -> Result<(), slint::EventLoopError> {
        Ok(())
    }
    fn invoke_from_event_loop(&self, event: Job) -> Result<(), slint::EventLoopError> {
        QUEUE.lock().unwrap().push_back(event);
        Ok(())
    }
}

struct P {
    w: Rc<MinimalSoftwareWindow>,
}
impl Platform for P {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.w.clone())
    }
    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(Proxy))
    }
}

fn pump(ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        slint::platform::update_timers_and_animations();
        loop {
            let j = QUEUE.lock().unwrap().pop_front();
            match j {
                Some(j) => j(),
                None => break,
            }
        }
        if Instant::now() >= end {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn sq_index(s: &str) -> u8 {
    let b = s.as_bytes();
    (b[0] - b'a') + 8 * (b[1] - b'1')
}

pub fn run(root: &str, args: &[String]) {
    let get = |k: &str, d: &str| -> String {
        args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned().unwrap_or(d.to_string())
    };
    let (w, h): (u32, u32) = (get("--w", "1280").parse().unwrap(), get("--h", "820").parse().unwrap());
    let out = get("--out", "/tmp/cfp");
    let script = get("--do", "shot:final");

    let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(P { w: win.clone() })).unwrap();
    let ui = MainWindow::new().unwrap();
    win.set_size(PhysicalSize::new(w, h));
    ui.show().unwrap();
    create_app(&ui, root);

    // same geometry as ui/main.slint
    let (panel, pad, bar, evalw) = (516.0f32, 16.0f32, 54.0f32, 26.0f32);
    let left = w as f32 - panel;
    let bs = (left - evalw - 3.0 * pad).min(h as f32 - 2.0 * bar - 4.0 * pad).max(240.0);
    let content = bs + evalw + 10.0;
    let x0 = panel + (left - content) / 2.0;
    let y0 = (h as f32 - (bs + 2.0 * bar + 16.0)) / 2.0;
    let (bx, by, cell) = (x0 + evalw + 10.0, y0 + bar + 8.0, bs / 8.0);
    let flipped = std::cell::Cell::new(false);
    let center = |sq: &str| -> LogicalPosition {
        let i = sq_index(sq);
        let (f, r) = ((i % 8) as f32, (i / 8) as f32);
        let (c, rr) = if flipped.get() { (7.0 - f, r) } else { (f, 7.0 - r) };
        LogicalPosition::new(bx + (c + 0.5) * cell, by + (rr + 0.5) * cell)
    };
    let click = |p: LogicalPosition| {
        win.dispatch_event(WindowEvent::PointerMoved { position: p });
        win.dispatch_event(WindowEvent::PointerPressed { position: p, button: PointerEventButton::Left });
        pump(30);
        win.dispatch_event(WindowEvent::PointerReleased { position: p, button: PointerEventButton::Left });
        pump(60);
    };

    let shot = |name: &str| {
        pump(250);
        win.request_redraw();
        let mut buf = vec![slint::Rgb8Pixel::default(); (w * h) as usize];
        win.draw_if_needed(|r| {
            r.render(&mut buf, w as usize);
        });
        let mut raw = Vec::with_capacity(buf.len() * 3);
        for p in &buf {
            raw.extend_from_slice(&[p.r, p.g, p.b]);
        }
        let path = format!("{}-{}.rgb", out, name);
        std::fs::write(&path, raw).unwrap();
        println!("shot {} ({}x{})", path, w, h);
    };

    pump(300);
    for tok in script.split_whitespace() {
        let (cmd, arg) = tok.split_once(':').unwrap_or((tok, ""));
        match cmd {
            "shot" => shot(if arg.is_empty() { "x" } else { arg }),
            "wait" => pump(arg.parse().unwrap_or(500)),
            "click" => click(center(arg)),
            "drag" => {
                let (a, b) = arg.split_once('-').unwrap();
                let (pa, pb) = (center(a), center(b));
                win.dispatch_event(WindowEvent::PointerMoved { position: pa });
                win.dispatch_event(WindowEvent::PointerPressed { position: pa, button: PointerEventButton::Left });
                pump(30);
                let mid = LogicalPosition::new((pa.x + pb.x) / 2.0, (pa.y + pb.y) / 2.0);
                win.dispatch_event(WindowEvent::PointerMoved { position: mid });
                pump(30);
                win.dispatch_event(WindowEvent::PointerMoved { position: pb });
                if arg.ends_with("!hold") {
                    continue;
                }
                pump(30);
                win.dispatch_event(WindowEvent::PointerReleased { position: pb, button: PointerEventButton::Left });
                pump(60);
            }
            "moves" => {
                with_app(|a| {
                    for u in arg.split(',') {
                        if let Ok(rec) = a.game.play_uci(u) {
                            a.after_move(&rec);
                        }
                    }
                });
                pump(60);
            }
            "new" => {
                let v: Vec<i32> = arg.split(',').map(|x| x.parse().unwrap_or(0)).collect();
                let (b, s, t) = (*v.first().unwrap_or(&-1), *v.get(1).unwrap_or(&0), *v.get(2).unwrap_or(&0));
                with_app(|a| a.start_game(b, s, t, false));
                flipped.set(with_app(|a| a.flipped).unwrap_or(false));
            }
            "opennew" => ui.set_new_open(true),
            "closenew" => ui.set_new_open(false),
            "selbot" => ui.set_sel_bot(arg.parse().unwrap()),
            "flip" => {
                with_app(|a| {
                    a.flipped = !a.flipped;
                    a.refresh();
                });
                flipped.set(!flipped.get());
            }
            "lang" => {
                with_app(|a| {
                    a.lang = crate::i18n::Lang::from_code(arg);
                    a.apply_lang();
                    a.refresh();
                });
            }
            "fen" => {
                with_app(|a| {
                    a.load_text(&arg.replace('_', " "));
                });
            }
            "tab" => {
                with_app(|a| {
                    if arg == "3" { a.load_archive(); }
                    a.set_tab(arg.parse().unwrap_or(0));
                });
            }
            "review" => {
                with_app(|a| a.start_review(arg.parse().unwrap_or(0)));
            }
            "pack" => {
                let (k, d) = arg.split_once(',').unwrap_or(("0", "1"));
                with_app(|a| a.pack_step(k.parse().unwrap_or(0), d.parse().unwrap_or(1)));
            }
            "ccwatch" => {
                with_app(|a| a.cc_watch(arg.parse().unwrap_or(0)));
            }
            "ccreview" => {
                with_app(|a| a.cc_review(arg.parse().unwrap_or(0)));
            }
            "archopen" => {
                with_app(|a| a.arch_open(arg.parse().unwrap_or(0)));
            }
            "dlsf" => {
                with_app(|a| a.download_engine());
            }
            "anim" => {
                with_app(|a| a.st.anim = arg.to_string());
            }
            "clock" => {
                let s = with_app(|a| a.clock.as_ref().map(|c| (c.w, c.b)).unwrap_or((0, 0))).unwrap();
                println!("CLOCK: {:?}", s);
            }
            "ccfake" => {
                with_app(|a| a.cc_fake());
            }
            "undo" => {
                with_app(|a| a.undo());
            }
            "resign" => {
                with_app(|a| a.resign());
            }
            "nav" => {
                with_app(|a| a.nav(arg.parse().unwrap_or(1)));
            }
            "promo" => {
                with_app(|a| a.promo_pick(arg.parse().unwrap_or(4)));
            }
            "assert-moves" => {
                let n = with_app(|a| a.game.moves.len()).unwrap();
                println!("moves={} (expected {})", n, arg);
            }
            "san" => {
                let s = with_app(|a| a.game.moves.iter().map(|m| m.san.clone()).collect::<Vec<_>>().join(" ")).unwrap();
                println!("SAN: {}", s);
            }
            "state" => {
                let s = with_app(|a| format!("fen={} lines={} thinking={} live_grades={} bar={:?}", a.game.fen(), a.lines.len(), a.thinking, a.live_grades.len(), a.last_bar)).unwrap();
                println!("STATE: {}", s);
            }
            _ => eprintln!("unknown step {}", tok),
        }
    }
    let _ = Arc::new(());
}
