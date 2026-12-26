//! Written, rule-based explanation of a reviewed move (offline, from the engine lines).

use shakmaty::fen::Fen;
use shakmaty::san::SanPlus;
use shakmaty::uci::UciMove;
use shakmaty::{CastlingMode, Chess, Color, Position, Role, Square};

use crate::review::{line_win, see, value, Ev};

fn piece(r: Role, ar: bool) -> &'static str {
    let (a, e) = match r {
        Role::Pawn => ("البيدق", "pawn"),
        Role::Knight => ("الحصان", "knight"),
        Role::Bishop => ("الفيل", "bishop"),
        Role::Rook => ("القلعة", "rook"),
        Role::Queen => ("الوزير", "queen"),
        Role::King => ("الملك", "king"),
    };
    if ar { a } else { e }
}

pub fn position(fen: &str) -> Option<Chess> {
    fen.parse::<Fen>().ok()?.into_position(CastlingMode::Standard).ok()
}

/// The first moves of an engine line in SAN.
fn line_san(start: &Chess, pv: &[String], plies: usize) -> Vec<String> {
    let mut p = start.clone();
    let mut out = vec![];
    for u in pv.iter().take(plies) {
        let Some(m) = u.parse::<UciMove>().ok().and_then(|u| u.to_move(&p).ok()) else { break };
        out.push(SanPlus::from_move_and_play_unchecked(&mut p, &m).to_string());
    }
    out
}

/// What a move does, one point per line.
fn ideas(before: &Chess, uci: &str, ar: bool) -> Vec<String> {
    let mut out = vec![];
    let Some(m) = uci.parse::<UciMove>().ok().and_then(|u| u.to_move(before).ok()) else { return out };
    let say = |a: String, e: String| if ar { a } else { e };
    let me = before.turn();
    let mut after = before.clone();
    after.play_unchecked(&m);
    if m.is_castle() {
        out.push(say("تبييت: يحمي الملك ويُدخل القلعة في اللعب".into(), "Castles: the king is safer and the rook joins".into()));
    }
    let to = m.to();
    if let Some(c) = m.capture() {
        let back = see(&after, to);
        let net = value(c) - back;
        let (a, e) = if net > 0 { ("ويربح مادة", "winning material") } else if net == 0 { ("بتبادل متكافئ", "an even trade") } else { ("مقابل مادة أكبر", "giving up more than it takes") };
        out.push(say(format!("يأخذ {} على {} {}", piece(c, true), to, a), format!("Takes the {} on {}, {}", piece(c, false), to, e)));
    }
    if let Some(r) = m.promotion() {
        out.push(say(format!("ترقية البيدق إلى {}", piece(r, true)), format!("Promotes to a {}", piece(r, false))));
    }
    if after.is_checkmate() {
        out.push(say("كش مات، تنتهي المباراة".into(), "Checkmate ends the game".into()));
        return out;
    }
    if after.is_check() {
        out.push(say("كش: يجبر الخصم على الرد على الملك".into(), "Check: the opponent must answer it".into()));
    }
    let role = m.role();
    let home = if me == Color::White { 0 } else { 7 };
    if matches!(role, Role::Knight | Role::Bishop) && m.from().is_some_and(|f| u32::from(f) / 8 == home) {
        out.push(say(format!("تطوير {} من الصف الخلفي", piece(role, true)), format!("Develops the {}", piece(role, false))));
    }
    let board = after.board();
    let centre = [Square::D4, Square::E4, Square::D5, Square::E5];
    if role == Role::Pawn && centre.contains(&to) {
        out.push(say("يحتل مربعًا مركزيًا ويوسع المساحة".into(), "Occupies the centre and gains space".into()));
    } else if centre.iter().any(|c| board.attacks_from(to).contains(*c)) {
        out.push(say("يزيد الضغط على المركز".into(), "Adds control of the centre".into()));
    }
    let mut targets = vec![];
    for sq in board.attacks_from(to) & board.by_color(!me) {
        let Some(r) = board.role_at(sq) else { continue };
        let undefended = board.attacks_to(sq, !me, board.occupied()).is_empty();
        if r != Role::King && (undefended || value(r) > value(role)) {
            targets.push(if ar { format!("{} على {}", piece(r, true), sq) } else { format!("the {} on {}", piece(r, false), sq) });
        }
    }
    if !targets.is_empty() {
        let list = targets.join(if ar { " و" } else { " and " });
        out.push(say(format!("يهدد {}", list), format!("Threatens {}", list)));
        if targets.len() > 1 {
            out.push(say("هجوم مزدوج (شوكة): يصعب إنقاذ الهدفين".into(), "A fork: hard to save both".into()));
        }
    }
    out
}

/// Own pieces the opponent can win right after the move.
fn dangers(after: &Chess, ar: bool) -> Vec<String> {
    let board = after.board();
    let mut out = vec![];
    for sq in board.by_color(!after.turn()) {
        let Some(r) = board.role_at(sq) else { continue };
        let gain = see(after, sq);
        if r != Role::King && gain > 0 {
            out.push(if ar { format!("{} على {} يمكن للخصم ربحه (نحو {} نقاط)", piece(r, true), sq, gain) } else { format!("The {} on {} can be won (about {} points)", piece(r, false), sq, gain) });
        }
    }
    out
}

/// `before_fen` is the position the move was played in.
pub fn explain(before_fen: &str, uci: &str, eb: Option<&Ev>, ea: Option<&Ev>, ar: bool) -> String {
    let Some(before) = position(before_fen) else { return String::new() };
    let Some(m) = uci.parse::<UciMove>().ok().and_then(|u| u.to_move(&before).ok()) else { return String::new() };
    let mut after = before.clone();
    let san = SanPlus::from_move_and_play_unchecked(&mut after, &m).to_string();
    let me = before.turn();
    let title = |a: &'static str, e: &'static str| if ar { a } else { e };
    let mut text = format!("{} {}\n", title("النقلة:", "Move:"), san);
    let mut section = |head: &str, lines: Vec<String>| {
        if !lines.is_empty() {
            text.push_str(&format!("\n▌ {}\n", head));
            for l in lines {
                text.push_str(&format!("• {}\n", l));
            }
        }
    };
    let mut what = ideas(&before, uci, ar);
    if what.is_empty() {
        what.push(title("نقلة هادئة لإعادة ترتيب القطع، دون تهديد مباشر", "A quiet move with no direct threat").into());
    }
    section(title("ماذا تفعل النقلة", "What it does"), what);
    section(title("المخاطر", "Risks"), dangers(&after, ar));
    let best = eb.and_then(|e| e.lines.first());
    // winning chances from the mover's side; engine scores are White's
    let mine = |w: f64| if me == Color::White { w } else { 100.0 - w };
    if let (Some(b), Some(a)) = (best, ea.and_then(|e| e.lines.first())) {
        let (from, to) = (mine(line_win(b)), mine(line_win(a)));
        let drop = from - to;
        let verdict = if drop < 2.0 { title("النقلة تحافظ على الوضعية", "The move keeps the position") } else if drop < 10.0 { title("تنازل صغير", "A small concession") } else if drop < 20.0 { title("خطأ واضح يغيّر ميزان المباراة", "A clear mistake") } else { title("خطأ كبير يقلب المباراة", "A serious mistake that swings the game") };
        section(title("التقييم", "Evaluation"), vec![format!("{} {:.0}% {} {:.0}%", title("فرص الفوز:", "Winning chances:"), from, title("←", "→"), to), verdict.into()]);
    }
    if let Some(b) = best.filter(|b| b.pv.first().is_some_and(|f| f != uci)) {
        let line = line_san(&before, &b.pv, 6);
        if let Some(first) = line.first() {
            let mut l = vec![format!("{} {}", title("الأفضل:", "Best:"), first)];
            l.extend(ideas(&before, &b.pv[0], ar));
            l.push(format!("{} \u{2066}{}\u{2069}", title("الخط:", "Line:"), line.join(" ")));
            section(title("البديل الأقوى", "The stronger choice"), l);
        }
    }
    if let Some(a) = ea.and_then(|e| e.lines.first()) {
        let line = line_san(&after, &a.pv, 6);
        if let Some(first) = line.first() {
            let mut l = vec![format!("{} {}", title("رد الخصم المتوقع:", "Expected reply:"), first)];
            l.extend(ideas(&after, &a.pv[0], ar));
            l.push(format!("{} \u{2066}{}\u{2069}", title("المتابعة:", "Continuation:"), line.join(" ")));
            section(title("ماذا يحدث بعدها", "What comes next"), l);
        }
    }
    text
}

#[cfg(test)]
mod tests {
    #[test]
    fn explains_a_fork_and_a_hanging_piece() {
        let fork = super::explain("r3k3/8/8/1N6/8/8/8/4K3 w - - 0 1", "b5c7", None, None, false);
        assert!(fork.contains("Check") && fork.contains("fork") || fork.contains("Threatens"), "{}", fork);
        let hang = super::explain("4k3/8/3p4/8/8/8/8/2Q1K3 w - - 0 1", "c1c5", None, None, false);
        assert!(hang.contains("can be won"), "{}", hang);
    }
}
