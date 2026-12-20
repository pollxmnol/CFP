// Performance profiles (quick / balanced / deep / auto / custom).

#[derive(Clone, Copy, Debug)]
pub struct ReviewP {
    pub depth: i32,
    pub multipv: i32,
    pub movetime: i32,
    pub verify: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Params {
    pub depth: i32,
    pub multipv: i32,
    pub show: usize,
    pub movetime: i32,
    pub threads: i32,
    pub hash: i32,
    pub play_depth: i32,
    pub review: ReviewP,
}

pub struct Sys {
    pub cpus: i32,
    pub ram_mb: i32,
    pub max_hash: i32,
}

fn pct(sys: &Sys, p: f64) -> i32 {
    ((sys.cpus as f64 * p).round() as i32).clamp(1, 64)
}

fn hash_for(sys: &Sys, mb: i32) -> i32 {
    mb.clamp(16, sys.max_hash.max(16))
}

pub fn mode_params(mode: &str, sys: &Sys) -> Params {
    let ram = if sys.ram_mb > 0 { sys.ram_mb } else { 8192 };
    match mode {
        "quick" => Params {
            depth: 14, multipv: 2, show: 1, movetime: 900, threads: pct(sys, 0.25), hash: hash_for(sys, 32), play_depth: 10,
            review: ReviewP { depth: 12, multipv: 2, movetime: 220, verify: false },
        },
        "deep" => Params {
            depth: 28, multipv: 3, show: 3, movetime: 15000, threads: (sys.cpus - 1).clamp(1, 32),
            hash: hash_for(sys, 1024.min((ram as f64 / 8.0).round() as i32)), play_depth: 16,
            review: ReviewP { depth: 24, multipv: 3, movetime: 6000, verify: true },
        },
        _ => Params {
            depth: 20, multipv: 2, show: 2, movetime: 4000, threads: pct(sys, 0.5),
            hash: hash_for(sys, 128.min((ram as f64 / 16.0).round() as i32)), play_depth: 13,
            review: ReviewP { depth: 16, multipv: 2, movetime: 900, verify: false },
        },
    }
}

/// `mode` may be auto; `tier` is the device speed class ("low"/"mid"/"high"/"").
pub fn effective_mode<'a>(mode: &'a str, tier: &str) -> &'a str {
    if mode == "auto" {
        match tier {
            "low" => "quick",
            _ => "balanced",
        }
    } else {
        mode
    }
}

pub fn profile(mode: &str, tier: &str, depth: i32, multipv: i32, threads: i32, hash: i32, sys: &Sys) -> Params {
    let m = effective_mode(mode, tier);
    if m == "custom" {
        let base = mode_params("balanced", sys);
        let d = depth.clamp(6, 60);
        let mpv = multipv.clamp(1, 6);
        return Params {
            depth: d,
            multipv: mpv.max(2),
            show: mpv as usize,
            movetime: 0,
            threads: if threads > 0 { threads.clamp(1, 64) } else { base.threads },
            hash: if hash > 0 { hash_for(sys, hash) } else { base.hash },
            play_depth: d.min(14),
            review: base.review,
        };
    }
    mode_params(m, sys)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn modes_scale_with_the_machine() {
        let s = Sys { cpus: 8, ram_mb: 16384, max_hash: 4096 };
        assert_eq!(mode_params("quick", &s).threads, 2);
        assert_eq!(mode_params("balanced", &s).threads, 4);
        assert_eq!(mode_params("deep", &s).threads, 7);
        assert_eq!(effective_mode("auto", "low"), "quick");
        let c = profile("custom", "", 30, 4, 0, 0, &s);
        assert_eq!((c.depth, c.show, c.multipv, c.movetime), (30, 4, 4, 0));
    }
}
