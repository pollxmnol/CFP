// Chess clocks.

use std::time::Instant;

pub const TIMES: [(&str, i64, i64); 10] = [
    ("∞", 0, 0), ("1+0", 60, 0), ("3+0", 180, 0), ("3+2", 180, 2), ("5+0", 300, 0),
    ("5+3", 300, 3), ("10+0", 600, 0), ("10+5", 600, 5), ("15+10", 900, 10), ("30+0", 1800, 0),
];

pub struct Clock {
    pub w: i64,
    pub b: i64,
    pub inc: i64,
    pub last: Option<Instant>,
    pub started: bool,
    base_s: i64,
}

impl Clock {
    pub fn new(base_s: i64, inc_s: i64) -> Clock {
        Clock { w: base_s * 1000, b: base_s * 1000, inc: inc_s * 1000, last: None, started: false, base_s }
    }
    /// The same time control, not started yet (for a rematch).
    pub fn fresh(&self) -> Clock {
        Clock::new(self.base_s, self.inc / 1000)
    }
    pub fn get(&self, white: bool) -> i64 {
        if white { self.w } else { self.b }
    }
    pub fn sub(&mut self, white: bool, ms: i64) {
        if white { self.w -= ms } else { self.b -= ms }
    }
    pub fn add(&mut self, white: bool, ms: i64) {
        self.sub(white, -ms)
    }
}

pub fn fmt(ms: i64) -> String {
    let ms = ms.max(0);
    if ms >= 3_600_000 {
        format!("{}:{:02}:{:02}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60)
    } else if ms >= 10_000 {
        format!("{}:{:02}", ms / 60_000, ms / 1000 % 60)
    } else {
        format!("0:{:02}.{}", ms / 1000, ms / 100 % 10)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn formats_like_a_clock() {
        assert_eq!(fmt(300_000), "5:00");
        assert_eq!(fmt(9_400), "0:09.4");
        assert_eq!(fmt(3_725_000), "1:02:05");
        assert_eq!(fmt(-5), "0:00.0");
        let mut c = Clock::new(180, 2);
        c.sub(true, 1500);
        c.add(true, c.inc);
        assert_eq!(c.get(true), 180_000 - 1500 + 2000);
    }
}
