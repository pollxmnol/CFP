// Piece animations: every .json file in the Anims folder is one animation.

use std::time::Instant;

#[derive(Clone, Debug)]
pub struct Anim {
    pub id: String,
    pub name: String,
    pub duration_ms: u64,
    pub easing: String,
    pub arc: f32,
    pub arc_knights: f32,
    pub scale: f32,
    pub rotate: f32,
}

pub struct Item {
    pub piece: i32,
    pub from: (f32, f32),
    pub to: (f32, f32),
    pub knight: bool,
}

pub struct ActiveAnim {
    pub start: Instant,
    pub def: Anim,
    pub items: Vec<Item>,
    pub hide: Vec<u8>,
}

fn builtin_default() -> Anim {
    Anim { id: "default".into(), name: "Smooth slide".into(), duration_ms: 170, easing: "ease_in_out".into(), arc: 0.0, arc_knights: 0.0, scale: 1.05, rotate: 0.0 }
}

fn parse(id: &str, v: &serde_json::Value) -> Anim {
    let f = |k: &str, d: f64| v.get(k).and_then(|x| x.as_f64()).unwrap_or(d);
    Anim {
        id: id.to_string(),
        name: v.get("name").and_then(|x| x.as_str()).unwrap_or(id).to_string(),
        duration_ms: f("duration_ms", 170.0).clamp(0.0, 2000.0) as u64,
        easing: v.get("easing").and_then(|x| x.as_str()).unwrap_or("ease_in_out").to_string(),
        arc: f("arc", 0.0).clamp(0.0, 2.0) as f32,
        arc_knights: f("arc_knights", f("arc", 0.0)).clamp(0.0, 2.0) as f32,
        scale: f("scale", 1.0).clamp(0.5, 2.0) as f32,
        rotate: f("rotate", 0.0).clamp(-90.0, 90.0) as f32,
    }
}

/// Animations found in `<root>/Anims`, "default" first.
pub fn list(root: &str) -> Vec<Anim> {
    let mut v: Vec<Anim> = vec![];
    if let Ok(rd) = std::fs::read_dir(format!("{}/Anims", root)) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()).map(|x| x.eq_ignore_ascii_case("json")) != Some(true) {
                continue;
            }
            if let (Some(stem), Ok(txt)) = (p.file_stem().and_then(|s| s.to_str()), std::fs::read_to_string(&p)) {
                if let Ok(j) = serde_json::from_str::<serde_json::Value>(&txt) {
                    v.push(parse(stem, &j));
                }
            }
        }
    }
    if v.is_empty() {
        v.push(builtin_default());
    }
    v.sort_by(|a, b| (a.id != "default", a.name.to_lowercase()).cmp(&(b.id != "default", b.name.to_lowercase())));
    v
}

pub fn ease(name: &str, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    match name {
        "linear" => t,
        "ease_in" => t * t,
        "ease_out" => 1.0 - (1.0 - t) * (1.0 - t),
        "ease_out_cubic" => 1.0 - (1.0 - t).powi(3),
        "ease_out_back" => {
            let (c1, c3) = (1.70158f32, 2.70158f32);
            1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
        }
        "ease_out_bounce" => {
            let (n1, d1) = (7.5625f32, 2.75f32);
            if t < 1.0 / d1 {
                n1 * t * t
            } else if t < 2.0 / d1 {
                let t = t - 1.5 / d1;
                n1 * t * t + 0.75
            } else if t < 2.5 / d1 {
                let t = t - 2.25 / d1;
                n1 * t * t + 0.9375
            } else {
                let t = t - 2.625 / d1;
                n1 * t * t + 0.984375
            }
        }
        "ease_out_elastic" => {
            if t == 0.0 || t == 1.0 {
                t
            } else {
                let c4 = (2.0 * std::f32::consts::PI) / 3.0;
                2f32.powf(-10.0 * t) * ((t * 10.0 - 0.75) * c4).sin() + 1.0
            }
        }
        _ => {
            // ease_in_out (default)
            if t < 0.5 { 2.0 * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(2) / 2.0 }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn easings_start_and_end_where_they_should() {
        for e in ["linear", "ease_in", "ease_out", "ease_in_out", "ease_out_cubic", "ease_out_back", "ease_out_bounce", "ease_out_elastic"] {
            assert!(ease(e, 0.0).abs() < 1e-4, "{}", e);
            assert!((ease(e, 1.0) - 1.0).abs() < 1e-3, "{}", e);
        }
    }
    #[test]
    fn parses_a_file_with_defaults() {
        let v: serde_json::Value = serde_json::from_str(r#"{"name":"X","duration_ms":250,"arc":0.3}"#).unwrap();
        let a = parse("x", &v);
        assert_eq!((a.duration_ms, a.arc, a.arc_knights, a.scale), (250, 0.3, 0.3, 1.0));
    }
}
