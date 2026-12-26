//! The held piece leans the way it is dragged. The software renderer cannot
//! rotate images, so the leaning piece is drawn here from its SVG.

use resvg::{tiny_skia, usvg};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

use crate::app::App;

const NAMES: [&str; 12] = ["wp", "wn", "wb", "wr", "wq", "wk", "bp", "bn", "bb", "br", "bq", "bk"];
/// The picture is larger than the piece so that leaning never clips it.
pub const ROOM: f32 = 1.3;

pub struct Lean {
    tree: usvg::Tree,
    start: f32,
    last: f32,
    angle: f32,
    drawn: Option<f32>,
}

/// Next angle in degrees: mostly the speed of the drag, plus a little for how
/// far the piece is from where it was picked up.
fn step(angle: f32, moved: f32, away: f32) -> f32 {
    let target = (moved * 110.0).clamp(-24.0, 24.0) + (away * 4.0).clamp(-10.0, 10.0);
    angle + (target - angle) * 0.22
}

fn draw(tree: &usvg::Tree, angle: f32, piece: f32) -> Option<Image> {
    let side = (piece * ROOM).round() as u32;
    let mut map = tiny_skia::Pixmap::new(side, side)?;
    let pad = (side as f32 - piece) / 2.0;
    let scale = piece / tree.size().width().max(tree.size().height());
    // lean around a point near the foot of the piece, like a pawn being tipped
    let t = tiny_skia::Transform::from_scale(scale, scale)
        .post_translate(pad, pad)
        .post_concat(tiny_skia::Transform::from_rotate_at(angle, side as f32 / 2.0, pad + piece * 0.8));
    resvg::render(tree, t, &mut map.as_mut());
    let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(map.data(), side, side);
    Some(Image::from_rgba8_premultiplied(buffer))
}

impl App {
    /// Called while a piece is held: `x` is the pointer in squares.
    pub fn drag_tick(&mut self, piece: i32, x: f32, cell_px: f32) {
        let Some(ui) = self.ui() else { return };
        if self.st.ui.anim_speed == 3 || !(0..12).contains(&piece) {
            return;
        }
        if self.lean.is_none() {
            let path = crate::packs::piece_dir(&self.root, &self.st.piece_pack).join(format!("{}.svg", NAMES[piece as usize]));
            let Some(tree) = std::fs::read(path).ok().and_then(|d| usvg::Tree::from_data(&d, &usvg::Options::default()).ok()) else { return };
            self.lean = Some(Lean { tree, start: x, last: x, angle: 0.0, drawn: None });
        }
        let Some(l) = self.lean.as_mut() else { return };
        l.angle = step(l.angle, x - l.last, x - l.start);
        l.last = x;
        if l.drawn.is_some_and(|d| (d - l.angle).abs() < 0.3) {
            return;
        }
        if let Some(img) = draw(&l.tree, l.angle, cell_px * 1.12) {
            l.drawn = Some(l.angle);
            ui.set_lean_image(img);
            ui.set_leaning(true);
        }
    }

    pub fn drag_end(&mut self) {
        self.lean = None;
        if let Some(ui) = self.ui() {
            ui.set_leaning(false);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn leans_with_the_drag_and_settles_when_still() {
        let mut a = 0.0;
        for _ in 0..10 {
            a = super::step(a, 0.2, 1.0);
        }
        assert!(a > 15.0);
        for _ in 0..40 {
            a = super::step(a, 0.0, 0.0);
        }
        assert!(a.abs() < 0.1);
    }
}
