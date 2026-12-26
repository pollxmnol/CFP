//! Board export (PNG / GIF) and two-computer play over the local network.

use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use shakmaty::Color;
use slint::ComponentHandle;

use crate::app::{App, Mode};
use crate::game::Game;
use crate::{logf, platform, with_app};

const PORT: u16 = 47800;

enum Link {
    Lan(TcpStream),
    Lichess { token: String, id: String },
}

pub struct Net {
    link: Link,
    pub color: Color,
}

impl Drop for Net {
    fn drop(&mut self) {
        if let Link::Lan(s) = &self.link {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

fn later(f: impl FnOnce(&mut App) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        with_app(|a| f(a));
    });
}

fn save_path(name: &str, ext: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        rfd::FileDialog::new().add_filter(ext, &[ext]).set_file_name(name).save_file()
    }
    #[cfg(not(windows))]
    {
        let _ = ext;
        Some(PathBuf::from(crate::user_dir()).join(name))
    }
}

impl App {
    /// The board as it is on screen, cut out of a window snapshot.
    fn board_image(&self) -> Option<image::RgbaImage> {
        let ui = self.ui()?;
        let shot = ui.window().take_snapshot().ok()?;
        let k = ui.window().scale_factor();
        let full = image::RgbaImage::from_raw(shot.width(), shot.height(), shot.as_bytes().to_vec())?;
        let (x, y) = ((ui.get_shot_x() * k) as u32, (ui.get_shot_y() * k) as u32);
        let side = (ui.get_shot_size() * k) as u32;
        let side = side.min(full.width().saturating_sub(x)).min(full.height().saturating_sub(y));
        (side > 0).then(|| image::imageops::crop_imm(&full, x, y, side, side).to_image())
    }

    pub fn export_png(&mut self) {
        let Some(img) = self.board_image() else { return self.export_done(false) };
        let Some(path) = save_path("position.png", "png") else { return };
        let ok = img.save_with_format(&path, image::ImageFormat::Png).map_err(|e| logf(&format!("png: {}", e))).is_ok();
        self.export_done(ok);
    }

    /// One frame per move from the start to the last move.
    pub fn export_gif(&mut self) {
        if self.review_busy || self.net.is_some() || self.drill.is_some() || self.trainer.is_some() || self.game.moves.is_empty() {
            return;
        }
        let Some(path) = save_path("game.gif", "gif") else { return };
        let view = self.game.view;
        let mut frames = vec![];
        for ply in 0..=self.game.moves.len() {
            self.game.goto(ply);
            self.selected = None;
            self.refresh();
            if let Some(img) = self.board_image() {
                frames.push(image::imageops::resize(&img, 480, 480, image::imageops::FilterType::Triangle));
            }
        }
        self.game.goto(view);
        self.refresh();
        // encoding is slow: keep the window responsive
        std::thread::spawn(move || {
            let write = || -> image::ImageResult<()> {
                let file = std::fs::File::create(&path)?;
                let mut enc = image::codecs::gif::GifEncoder::new_with_speed(file, 10);
                enc.set_repeat(image::codecs::gif::Repeat::Infinite)?;
                let last = frames.len().saturating_sub(1);
                for (i, f) in frames.into_iter().enumerate() {
                    let ms = if i == last { 3000 } else { 900 };
                    enc.encode_frame(image::Frame::from_parts(f, 0, 0, image::Delay::from_numer_denom_ms(ms, 1)))?;
                }
                Ok(())
            };
            let ok = write().map_err(|e| logf(&format!("gif: {}", e))).is_ok();
            later(move |a| a.export_done(ok));
        });
    }

    fn export_done(&mut self, ok: bool) {
        let msg = self.x(if ok { "export-ok" } else { "export-fail" });
        self.toast(msg);
    }

    pub fn net_host(&mut self) {
        self.net_stop();
        let listener = match TcpListener::bind(("0.0.0.0", PORT)) {
            Ok(l) if l.set_nonblocking(true).is_ok() => l,
            _ => return self.net_message("net-fail"),
        };
        // connecting a UDP socket sends nothing; it only picks the local address
        let ip = UdpSocket::bind("0.0.0.0:0")
            .and_then(|s| s.connect("192.168.255.254:9").and_then(|_| s.local_addr()))
            .map(|a| a.ip().to_string())
            .unwrap_or_else(|_| "?".into());
        self.net_status = format!("{} {}", self.x("net-waiting"), ip);
        self.refresh();
        let gen = self.net_gen;
        std::thread::spawn(move || {
            let end = Instant::now() + Duration::from_secs(180);
            while Instant::now() < end {
                if let Ok((stream, _)) = listener.accept() {
                    if stream.set_nonblocking(false).is_ok() {
                        later(move |a| a.net_start(gen, stream, Color::White));
                    }
                    return;
                }
                std::thread::sleep(Duration::from_millis(200));
                // stop listening once the player cancels
                let (tx, rx) = std::sync::mpsc::channel();
                later(move |a| {
                    let _ = tx.send(a.net_gen == gen);
                });
                if rx.recv_timeout(Duration::from_secs(2)) == Ok(false) {
                    return;
                }
            }
            later(move |a| a.net_failed(gen));
        });
    }

    pub fn net_join(&mut self, host: String) {
        self.net_stop();
        let Ok(ip) = host.trim().parse::<std::net::IpAddr>() else { return self.net_message("net-fail") };
        self.net_message("net-connecting");
        let gen = self.net_gen;
        std::thread::spawn(move || match TcpStream::connect_timeout(&(ip, PORT).into(), Duration::from_secs(8)) {
            Ok(stream) => later(move |a| a.net_start(gen, stream, Color::Black)),
            Err(e) => {
                logf(&format!("join: {}", e));
                later(move |a| a.net_failed(gen));
            }
        });
    }

    fn net_message(&mut self, key: &str) {
        self.net_status = self.x(key).to_string();
        self.refresh();
    }

    fn net_failed(&mut self, gen: u64) {
        if gen == self.net_gen {
            self.net_message("net-fail");
        }
    }

    /// Leave the network game (or stop waiting for one).
    pub fn net_stop(&mut self) {
        self.net_gen += 1;
        self.net = None;
        self.net_status.clear();
        self.restart_search();
        self.refresh();
    }

    fn net_start(&mut self, gen: u64, stream: TcpStream, color: Color) {
        if gen != self.net_gen || self.review_busy {
            return;
        }
        let Ok(reader) = stream.try_clone() else { return self.net_message("net-fail") };
        self.new_game_state(Game::new());
        // new_game_state dropped any earlier connection and moved the generation on
        let gen = self.net_gen;
        self.net = Some(Net { link: Link::Lan(stream), color });
        self.mode = Mode::Free;
        self.clock = Some(crate::clock::Clock::new(600, 0));
        self.flipped = color == Color::Black;
        self.auto_flip = false;
        self.tab = 0;
        self.net_status = self.x("net-on").to_string();
        platform::play("game-start");
        self.restart_search();
        self.refresh();
        std::thread::spawn(move || {
            for line in BufReader::new(reader).lines() {
                let Ok(line) = line else { break };
                later(move |a| a.net_receive(gen, &line));
            }
            later(move |a| {
                if a.net_gen == gen {
                    a.net = None;
                    a.net_message("net-lost");
                    a.restart_search();
                }
            });
        });
    }

    pub fn net_color(&self) -> Option<Color> {
        self.net.as_ref().map(|n| n.color)
    }

    pub fn li_attach(&mut self, token: String, id: String, color: Color) {
        self.net = Some(Net { link: Link::Lichess { token, id }, color });
        self.mode = Mode::Free;
        self.clock = None;
        self.flipped = color == Color::Black;
        self.auto_flip = false;
        self.tab = 0;
        self.net_status = "Lichess".into();
        platform::play("game-start");
        self.restart_search();
        self.refresh();
    }

    pub fn net_finish(&mut self, key: &str) {
        self.net = None;
        self.net_message(key);
        self.restart_search();
    }

    pub fn net_send(&mut self, line: &str) {
        if let Some(n) = self.net.as_mut() {
            match &mut n.link {
                Link::Lan(s) => {
                    if writeln!(s, "{}", line).is_err() {
                        logf("network send failed");
                    }
                }
                Link::Lichess { token, id } => crate::lichess::send(token.clone(), id.clone(), line.to_string()),
            }
        }
    }

    fn net_receive(&mut self, gen: u64, line: &str) {
        let Some(color) = self.net.as_ref().map(|n| n.color) else { return };
        if gen != self.net_gen {
            return;
        }
        if self.lan_receive(line) {
            return;
        }
        self.game.goto(self.game.moves.len());
        if line == "resign" && self.game.end().is_none() {
            self.game.resign(color.other());
            platform::play("game-end");
            self.trigger_end_fx();
            self.refresh();
        } else if let Some(uci) = line.strip_prefix("move ") {
            // only the opponent's turn, and only legal moves
            if self.game.turn() != color {
                if let Ok(rec) = self.game.play_uci(uci) {
                    self.after_move(&rec);
                }
            }
        }
    }
}
