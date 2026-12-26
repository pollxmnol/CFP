// Game state: positions, moves, results, PGN. Rules come from `shakmaty`.

use shakmaty::fen::Fen;
use shakmaty::san::{San, SanPlus};
use shakmaty::uci::UciMove as Uci;
use shakmaty::{CastlingMode, Chess, Color, EnPassantMode, Move, Position, Role, Square};

pub const START_FEN: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";

#[derive(Clone, Debug)]
pub struct MoveRec {
    pub from: u8,
    pub to: u8,
    pub promo: Option<Role>,
    pub san: String,
    pub uci: String,
    pub capture: bool,
    pub castle: bool,
    pub check: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Checkmate(Color), // winner
    Stalemate,
    Insufficient,
    SeventyFiveMove,
    Fivefold,
    Resign(Color), // winner
    Timeout(Color), // winner
    Variant(Color), // three checks given, or king on the hill
    ThreefoldClaim,
    FiftyClaim,
    Agreed, // draw agreed between two players
}

#[derive(Debug)]
#[derive(Clone)]
pub struct Game {
    /// 0 standard, 1 three-check, 2 king of the hill
    pub variant: u8,
    pub root_fen: String,
    pub moves: Vec<MoveRec>,
    pos: Vec<Chess>, // pos[i] = position after i moves
    pub view: usize,
    pub resigned: Option<Color>, // winner
    pub timed_out: Option<Color>, // winner
    /// Draw claimed by a player (threefold / 50-move rule).
    pub claimed: Option<End>,
    /// Result header of a loaded PGN, kept so saving does not lose it.
    pub recorded: Option<&'static str>,
}

fn key(pos: &Chess) -> String {
    let f = Fen::from_position(pos.clone(), EnPassantMode::Legal).to_string();
    f.split(' ').take(4).collect::<Vec<_>>().join(" ")
}

pub fn parse_fen(s: &str) -> Result<Chess, String> {
    let s = s.trim();
    // accept 2..6 fields, fill in the rest like the old UI did
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() < 2 {
        return Err("fen".into());
    }
    let mut v: Vec<String> = parts.iter().map(|x| x.to_string()).collect();
    while v.len() < 6 {
        v.push(match v.len() {
            2 => "-".into(),
            3 => "-".into(),
            4 => "0".into(),
            _ => "1".into(),
        });
    }
    let full = v.join(" ");
    let fen: Fen = full.parse().map_err(|_| "fen".to_string())?;
    fen.into_position(CastlingMode::Standard).map_err(|_| "fen".to_string())
}

/// Scharnagl numbering of the Chess960 back rank.
fn start_960(id: u32) -> String {
    let mut n = id % 960;
    let mut row = [' '; 8];
    row[(n % 4 * 2 + 1) as usize] = 'B';
    n /= 4;
    row[(n % 4 * 2) as usize] = 'B';
    n /= 4;
    let free = |row: &[char; 8], k: u32| (0..8).filter(|i| row[*i] == ' ').nth(k as usize).unwrap_or(0);
    let q = free(&row, n % 6);
    row[q] = 'Q';
    n /= 6;
    const KNIGHTS: [(u32, u32); 10] = [(0, 1), (0, 2), (0, 3), (0, 4), (1, 2), (1, 3), (1, 4), (2, 3), (2, 4), (3, 4)];
    let (a, b) = KNIGHTS[n as usize];
    let (x, y) = (free(&row, a), free(&row, b));
    row[x] = 'N';
    row[y] = 'N';
    for piece in ['R', 'K', 'R'] {
        let i = free(&row, 0);
        row[i] = piece;
    }
    let white: String = row.iter().collect();
    format!("{}/pppppppp/8/8/8/8/PPPPPPPP/{} w KQkq - 0 1", white.to_lowercase(), white)
}

/// PGN names of the variants, by variant number (1..=3).
const VARIANT_TAGS: [&str; 3] = ["Three-check", "King of the Hill", "Chess960"];

fn sq(i: u8) -> Square {
    Square::new(i as u32)
}

/// In Chess960 a castling move goes from the king to its own rook.
fn castling_mode(variant: u8) -> CastlingMode {
    if variant == 3 { CastlingMode::Chess960 } else { CastlingMode::Standard }
}

fn uci_squares(m: &Move, mode: CastlingMode) -> (u8, u8, Option<Role>) {
    match Uci::from_move(m, mode) {
        Uci::Normal { from, to, promotion } => (u32::from(from) as u8, u32::from(to) as u8, promotion),
        _ => (0, 0, None),
    }
}

impl Game {
    pub fn new() -> Game {
        Game::from_position(Chess::default())
    }

    /// One of the 960 starting positions (518 is the usual one).
    pub fn new_960(id: u32) -> Result<Game, String> {
        let fen: Fen = start_960(id).parse().map_err(|_| "fen".to_string())?;
        let mut g = Game::from_position(fen.into_position(CastlingMode::Chess960).map_err(|_| "fen".to_string())?);
        g.variant = 3;
        Ok(g)
    }

    pub fn from_fen(fen: &str) -> Result<Game, String> {
        Ok(Game::from_position(parse_fen(fen)?))
    }

    fn from_position(p: Chess) -> Game {
        Game {
            root_fen: Fen::from_position(p.clone(), EnPassantMode::Legal).to_string(),
            moves: vec![],
            pos: vec![p],
            view: 0,
            resigned: None,
            variant: 0,
            timed_out: None,
            claimed: None,
            recorded: None,
        }
    }

    /// The opening book is a tree of moves from the normal start position, so it
    /// means nothing for a game that began from a custom FEN.
    pub fn from_standard_start(&self) -> bool {
        self.root_fen.split(' ').take(4).eq(START_FEN.split(' ').take(4))
    }

    pub fn current(&self) -> &Chess {
        &self.pos[self.view]
    }

    pub fn head(&self) -> &Chess {
        self.pos.last().unwrap()
    }

    /// FEN of the position after `i` moves.
    pub fn fen_at(&self, i: usize) -> String {
        Fen::from_position(self.pos[i.min(self.pos.len() - 1)].clone(), EnPassantMode::Legal).to_string()
    }

    pub fn legal_count_at(&self, i: usize) -> usize {
        self.pos[i.min(self.pos.len() - 1)].legal_moves().len()
    }

    /// 1 = checkmate, 2 = draw by stalemate/insufficient material, 0 = still going.
    pub fn terminal_at(&self, i: usize) -> u8 {
        let p = &self.pos[i.min(self.pos.len() - 1)];
        if p.is_checkmate() {
            1
        } else if p.is_stalemate() || p.is_insufficient_material() {
            2
        } else {
            0
        }
    }

    pub fn king_sq(&self, c: Color) -> Option<u8> {
        self.current().board().king_of(c).map(|s| u32::from(s) as u8)
    }

    pub fn at_head(&self) -> bool {
        self.view == self.moves.len()
    }

    pub fn fen(&self) -> String {
        Fen::from_position(self.current().clone(), EnPassantMode::Legal).to_string()
    }

    /// Start position plus the moves up to the displayed one, so the engine sees repetitions.
    pub fn uci_position(&self) -> String {
        let mut s = self.fen_at(0);
        if self.view > 0 {
            s.push_str(" moves");
            for m in self.moves.iter().take(self.view) {
                s.push(' ');
                s.push_str(&m.uci);
            }
        }
        s
    }

    /// Side to move at the end of the game, whatever is displayed.
    pub fn head_turn(&self) -> Color {
        self.head().turn()
    }

    pub fn turn(&self) -> Color {
        self.current().turn()
    }

    /// Every legal move as (from, to, promotion).
    pub fn legal(&self) -> Vec<(u8, u8, Option<Role>)> {
        let mode = castling_mode(self.variant);
        self.current().legal_moves().iter().map(|m| uci_squares(m, mode)).collect()
    }

    pub fn needs_promotion(&self, from: u8, to: u8) -> bool {
        self.legal().iter().any(|&(f, t, p)| f == from && t == to && p.is_some())
    }

    /// Plays a move at the current view (dropping any later moves).
    pub fn play(&mut self, from: u8, to: u8, promo: Option<Role>) -> Result<MoveRec, String> {
        if self.end().is_some() && self.at_head() {
            return Err("over".into());
        }
        let pos = self.current().clone();
        let mv = pos
            .legal_moves()
            .into_iter()
            .find(|m| uci_squares(m, castling_mode(self.variant)) == (from, to, promo))
            .ok_or_else(|| "illegal".to_string())?;
        let capture = mv.is_capture();
        let castle = mv.is_castle();
        let uci = Uci::from_move(&mv, castling_mode(self.variant)).to_string();
        let sanplus = SanPlus::from_move(pos.clone(), &mv);
        let mut next = pos;
        next.play_unchecked(&mv);
        let rec = MoveRec {
            from,
            to,
            promo,
            san: sanplus.to_string(),
            uci,
            capture,
            castle,
            check: next.is_check(),
        };
        self.moves.truncate(self.view);
        self.pos.truncate(self.view + 1);
        self.resigned = None;
        self.timed_out = None;
        self.claimed = None;
        self.recorded = None;
        self.moves.push(rec.clone());
        self.pos.push(next);
        self.view = self.moves.len();
        Ok(rec)
    }

    /// Plays a move given in UCI notation (engine output).
    pub fn play_uci(&mut self, u: &str) -> Result<MoveRec, String> {
        let uci: Uci = u.parse().map_err(|_| "uci".to_string())?;
        match uci {
            Uci::Normal { from, to, promotion } => self.play(u32::from(from) as u8, u32::from(to) as u8, promotion),
            _ => Err("uci".into()),
        }
    }

    pub fn goto(&mut self, i: usize) {
        self.view = i.min(self.moves.len());
    }

    /// Removes the last `n` moves.
    pub fn undo(&mut self, n: usize) {
        let keep = self.moves.len().saturating_sub(n);
        self.moves.truncate(keep);
        self.pos.truncate(keep + 1);
        self.view = keep;
        self.resigned = None;
        self.timed_out = None;
        self.claimed = None;
        self.recorded = None;
    }

    pub fn resign(&mut self, loser: Color) {
        self.resigned = Some(!loser);
    }

    pub fn timeout(&mut self, loser: Color) {
        self.timed_out = Some(!loser);
    }

    /// How the game ended at the head position, if it did.
    pub fn end(&self) -> Option<End> {
        if let Some(w) = self.resigned {
            return Some(End::Resign(w));
        }
        if let Some(w) = self.timed_out {
            // FIDE 6.9: no win on time for a side that cannot possibly mate
            if self.head().has_insufficient_material(w) {
                return Some(End::Insufficient);
            }
            return Some(End::Timeout(w));
        }
        if let Some(e) = self.claimed {
            return Some(e);
        }
        if let Some(w) = self.variant_winner() {
            return Some(End::Variant(w));
        }
        let p = self.head();
        // Checkmate takes precedence over the 75-move automatic draw.
        if p.is_checkmate() {
            return Some(End::Checkmate(!p.turn()));
        }
        if p.is_stalemate() {
            return Some(End::Stalemate);
        }
        // In king of the hill a bare king can still win; in three-check any
        // piece can still give check, so only two bare kings are a dead draw.
        let dead = match self.variant {
            1 => p.board().occupied().count() == 2,
            2 => false,
            _ => p.is_insufficient_material(),
        };
        if dead {
            return Some(End::Insufficient);
        }
        // FIDE automatic draw thresholds. The 50-move and threefold rules
        // are claimable, not automatic; do not end a game merely because a
        // player has reached a claimable position.
        if p.halfmoves() >= 150 {
            return Some(End::SeventyFiveMove);
        }
        let k = key(p);
        let n = self.pos.iter().filter(|q| key(q) == k).count();
        if n >= 5 {
            return Some(End::Fivefold);
        }
        None
    }

    /// Draw the player to move may claim in the head position, if any.
    pub fn claimable(&self) -> Option<End> {
        if self.end().is_some() {
            return None;
        }
        let p = self.head();
        let k = key(p);
        if self.pos.iter().filter(|q| key(q) == k).count() >= 3 {
            Some(End::ThreefoldClaim)
        } else if p.halfmoves() >= 100 {
            Some(End::FiftyClaim)
        } else {
            None
        }
    }

    /// Checks `by` has given over the whole game.
    pub fn checks(&self, by: shakmaty::Color) -> usize {
        self.pos.iter().skip(1).filter(|p| p.is_check() && p.turn() != by).count()
    }

    fn variant_winner(&self) -> Option<shakmaty::Color> {
        use shakmaty::{Color, Square};
        let p = self.head();
        match self.variant {
            1 => [Color::White, Color::Black].into_iter().find(|c| self.checks(*c) >= 3),
            2 => [Color::White, Color::Black].into_iter().find(|c| p.board().king_of(*c).is_some_and(|k| [Square::D4, Square::E4, Square::D5, Square::E5].contains(&k))),
            _ => None,
        }
    }

    pub fn claim_draw(&mut self) -> bool {
        self.claimed = self.claimable();
        self.claimed.is_some()
    }

    pub fn board(&self) -> [i8; 64] {
        piece_array(self.current())
    }

    /// Opponent pieces taken by `by` up to the viewed position (pawns first),
    /// and `by`'s material lead on the board.
    pub fn captured(&self, by: shakmaty::Color) -> (Vec<shakmaty::Role>, i32) {
        use shakmaty::Role::*;
        let them = by.other();
        let count = |p: &shakmaty::Chess, c: shakmaty::Color, r: shakmaty::Role| (p.board().by_color(c) & p.board().by_role(r)).count() as i32;
        let mut taken = vec![];
        let mut lead = 0;
        for (role, value) in [(Pawn, 1), (Knight, 3), (Bishop, 3), (Rook, 5), (Queen, 9)] {
            // only a capture lowers the opponent's count between two positions
            for w in self.pos[..=self.view].windows(2) {
                for _ in 0..(count(&w[0], them, role) - count(&w[1], them, role)).max(0) {
                    taken.push(role);
                }
            }
            lead += value * (count(self.current(), by, role) - count(self.current(), them, role));
        }
        (taken, lead)
    }

    pub fn king_in_check(&self) -> Option<u8> {
        let p = self.current();
        if p.is_check() {
            p.board().king_of(p.turn()).map(|s| u32::from(s) as u8)
        } else {
            None
        }
    }

    pub fn last_move(&self) -> Option<(u8, u8)> {
        if self.view == 0 {
            None
        } else {
            let m = &self.moves[self.view - 1];
            Some((m.from, m.to))
        }
    }

    // ---------------- PGN ----------------

    pub fn pgn(&self, white: &str, black: &str) -> String {
        let result = match self.end() {
            Some(End::Checkmate(c)) | Some(End::Resign(c)) | Some(End::Timeout(c)) | Some(End::Variant(c)) => {
                if c == Color::White { "1-0" } else { "0-1" }
            }
            Some(_) => "1/2-1/2",
            None => self.recorded.unwrap_or("*"),
        };
        let mut s = String::new();
        s.push_str("[Event \"CFP game\"]\n[Site \"CFP\"]\n");
        s.push_str(&format!("[White \"{}\"]\n[Black \"{}\"]\n[Result \"{}\"]\n", white, black, result));
        if let Some(name) = (self.variant as usize).checked_sub(1).and_then(|i| VARIANT_TAGS.get(i)) {
            s.push_str(&format!("[Variant \"{}\"]\n", name));
        }
        if self.root_fen != START_FEN || self.variant == 3 {
            s.push_str(&format!("[SetUp \"1\"]\n[FEN \"{}\"]\n", self.root_fen));
        }
        s.push('\n');
        let root = &self.pos[0];
        let mut n = root.fullmoves().get();
        let mut white_to_move = root.turn() == Color::White;
        let mut line = String::new();
        for (i, m) in self.moves.iter().enumerate() {
            if white_to_move {
                line.push_str(&format!("{}. {} ", n, m.san));
            } else {
                if i == 0 {
                    line.push_str(&format!("{}... ", n));
                }
                line.push_str(&format!("{} ", m.san));
                n += 1;
            }
            white_to_move = !white_to_move;
        }
        line.push_str(result);
        s.push_str(&wrap(&line, 90));
        s.push('\n');
        s
    }

    pub fn from_pgn(text: &str) -> Result<Game, String> {
        // headers
        let mut fen: Option<String> = None;
        let mut body = String::new();
        let mut result: Option<&'static str> = None;
        let mut variant = 0u8;
        for l in text.trim_start_matches('\u{feff}').lines() {
            let t = l.trim();
            if t.starts_with('[') && t.ends_with(']') {
                // A tag pair after the moves starts the next game: stop there.
                let tag = t[1..].starts_with(|c: char| c.is_ascii_alphabetic()) && t.ends_with("\"]");
                if tag && !body.trim().is_empty() {
                    break;
                }
                if let Some(rest) = t.strip_prefix("[Result \"") {
                    result = match rest.trim_end_matches("\"]") {
                        "1-0" => Some("1-0"),
                        "0-1" => Some("0-1"),
                        "1/2-1/2" => Some("1/2-1/2"),
                        _ => None,
                    };
                }
                if let Some(rest) = t.strip_prefix("[Variant \"") {
                    let name = rest.trim_end_matches("\"]");
                    variant = VARIANT_TAGS.iter().position(|v| v.eq_ignore_ascii_case(name)).map(|i| i as u8 + 1).unwrap_or(0);
                }
                if let Some(rest) = t.strip_prefix("[FEN \"") {
                    fen = Some(rest.trim_end_matches("\"]").to_string());
                }
                continue;
            }
            body.push_str(l);
            body.push('\n');
        }
        let mut g = match fen {
            // Chess960 castling rights only make sense in that mode
            Some(f) if variant == 3 => {
                let parsed: Fen = f.parse().map_err(|_| "fen".to_string())?;
                Game::from_position(parsed.into_position(CastlingMode::Chess960).map_err(|_| "fen".to_string())?)
            }
            Some(f) => Game::from_fen(&f)?,
            None => Game::new(),
        };
        g.variant = variant;
        // Strip brace comments, semicolon-to-EOL comments, and nested
        // variations. Semicolon comments must be consumed through the newline;
        // skipping only the ';' leaves prose to be parsed as SAN.
        let mut clean = String::with_capacity(body.len());
        let (mut brace, mut paren, mut semicolon) = (0usize, 0usize, false);
        for ch in body.chars() {
            if semicolon {
                if ch == '\n' || ch == '\r' {
                    semicolon = false;
                    clean.push(' ');
                }
                continue;
            }
            match ch {
                ';' if brace == 0 && paren == 0 => semicolon = true,
                '{' if paren == 0 => brace += 1,
                '}' if brace > 0 => brace -= 1,
                '(' if brace == 0 => paren += 1,
                ')' if brace == 0 && paren > 0 => paren -= 1,
                _ if brace == 0 && paren == 0 => clean.push(ch),
                _ => {}
            }
        }
        // Castling written with zeros would otherwise be read as a move number.
        let clean = clean.replace("0-0-0", "O-O-O").replace("0-0", "O-O");
        let mut count = 0;
        for raw in clean.split_whitespace() {
            let mut tok = raw.trim();
            if tok.is_empty() || tok.starts_with('$') {
                continue;
            }
            if matches!(tok, "1-0" | "0-1" | "1/2-1/2" | "*") {
                break;
            }
            // Move numbers may be separate ("12... e5") or attached
            // ("12.e4", "12...e5"). Remove the complete numeric prefix.
            let digits = tok.bytes().take_while(|b| b.is_ascii_digit()).count();
            if digits > 0 {
                tok = &tok[digits..];
                tok = tok.trim_start_matches('.');
            }
            if tok.is_empty() || tok == "..." {
                continue;
            }
            // Ignore standalone annotation glyphs and common en-passant suffix.
            if tok.chars().all(|c| matches!(c, '!' | '?')) || tok == "e.p." {
                continue;
            }
            tok = tok.trim_end_matches(['!', '?']);
            if tok.is_empty() {
                continue;
            }
            let san: San = tok.parse().map_err(|_| format!("san:{}", tok))?;
            let mv = san.to_move(g.head()).map_err(|_| format!("illegal:{}", tok))?;
            let (f, t, p) = uci_squares(&mv, castling_mode(g.variant));
            g.play(f, t, p).map_err(|_| format!("illegal:{}", tok))?;
            count += 1;
        }
        if count == 0 && g.root_fen == START_FEN {
            return Err("empty".into());
        }
        g.recorded = result;
        g.view = 0;
        Ok(g)
    }
}

fn wrap(s: &str, width: usize) -> String {
    let mut out = String::new();
    let mut col = 0;
    for w in s.split(' ') {
        if col + w.len() + 1 > width && col > 0 {
            out.push('\n');
            col = 0;
        } else if col > 0 {
            out.push(' ');
            col += 1;
        }
        out.push_str(w);
        col += w.len();
    }
    out
}

/// 0..11 = P N B R Q K (white), p n b r q k (black); -1 = empty. Index 0 = a1.
pub fn piece_array(pos: &Chess) -> [i8; 64] {
    let mut a = [-1i8; 64];
    for i in 0..64u8 {
        if let Some(p) = pos.board().piece_at(sq(i)) {
            let r = match p.role {
                Role::Pawn => 0,
                Role::Knight => 1,
                Role::Bishop => 2,
                Role::Rook => 3,
                Role::Queen => 4,
                Role::King => 5,
            };
            a[i as usize] = r + if p.color == Color::Black { 6 } else { 0 };
        }
    }
    a
}


/// Converts engine PV (UCI) to SAN from `fen`, at most `max` plies.
pub fn pv_to_san(fen: &str, pv: &[String], max: usize) -> Vec<String> {
    let mut pos = match parse_fen(fen) {
        Ok(p) => p,
        Err(_) => return vec![],
    };
    let mut out = vec![];
    for u in pv.iter().take(max) {
        let uci: Uci = match u.parse() {
            Ok(x) => x,
            Err(_) => break,
        };
        let mv = match uci.to_move(&pos) {
            Ok(m) => m,
            Err(_) => break,
        };
        out.push(SanPlus::from_move_and_play_unchecked(&mut pos, &mv).to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sqi(s: &str) -> u8 {
        let b = s.as_bytes();
        (b[0] - b'a') + 8 * (b[1] - b'1')
    }

    #[test]
    fn plays_and_names_moves() {
        let mut g = Game::new();
        for u in ["e2e4", "e7e5", "g1f3", "b8c6", "f1b5"] {
            g.play_uci(u).unwrap();
        }
        let san: Vec<_> = g.moves.iter().map(|m| m.san.as_str()).collect();
        assert_eq!(san, ["e4", "e5", "Nf3", "Nc6", "Bb5"]);
        assert!(g.play(sqi("e2"), sqi("e5"), None).is_err());
    }

    #[test]
    fn castling_uses_king_squares_and_flags() {
        let mut g = Game::from_fen("r3k2r/8/8/8/8/8/8/R3K2R w KQkq - 0 1").unwrap();
        let m = g.play(sqi("e1"), sqi("g1"), None).unwrap();
        assert!(m.castle);
        assert_eq!(m.san, "O-O");
        assert_eq!((m.from, m.to), (sqi("e1"), sqi("g1")));
    }

    #[test]
    fn promotion_needs_a_choice() {
        let mut g = Game::from_fen("8/P6k/8/8/8/8/8/K7 w - - 0 1").unwrap();
        assert!(g.needs_promotion(sqi("a7"), sqi("a8")));
        assert!(g.play(sqi("a7"), sqi("a8"), None).is_err());
        let m = g.play(sqi("a7"), sqi("a8"), Some(Role::Queen)).unwrap();
        assert_eq!(m.san, "a8=Q");
    }

    #[test]
    fn detects_mate_stalemate_and_blocks_further_moves() {
        let mut g = Game::new();
        for u in ["f2f3", "e7e5", "g2g4", "d8h4"] {
            g.play_uci(u).unwrap();
        }
        assert_eq!(g.end(), Some(End::Checkmate(Color::Black)));
        assert!(g.moves.last().unwrap().san.ends_with('#'));
        assert!(g.play_uci("a2a3").is_err());
        let s = Game::from_fen("7k/5Q2/6K1/8/8/8/8/8 b - - 0 1").unwrap();
        assert_eq!(s.end(), Some(End::Stalemate));
    }

    #[test]
    fn threefold_repetition_and_fifty_move() {
        let mut g = Game::new();
        for _ in 0..2 {
            for u in ["g1f3", "g8f6", "f3g1", "f6g8"] {
                g.play_uci(u).unwrap();
            }
        }
        // Threefold is claimable, not an automatic end.
        assert_eq!(g.end(), None);
        for _ in 0..2 {
            for u in ["g1f3", "g8f6", "f3g1", "f6g8"] {
                g.play_uci(u).unwrap();
            }
        }
        assert_eq!(g.end(), Some(End::Fivefold));
        let f = Game::from_fen("8/8/4k3/8/8/4K3/8/7R w - - 100 80").unwrap();
        assert_eq!(f.end(), None); // 50 moves are claimable, not automatic.
        let f = Game::from_fen("8/8/4k3/8/8/4K3/8/7R w - - 150 105").unwrap();
        assert_eq!(f.end(), Some(End::SeventyFiveMove));
    }

    #[test]
    fn undo_goto_and_truncation() {
        let mut g = Game::new();
        for u in ["e2e4", "e7e5", "g1f3"] {
            g.play_uci(u).unwrap();
        }
        g.goto(1);
        assert_eq!(g.fen().split(' ').nth(1), Some("b"));
        g.play_uci("c7c5").unwrap(); // replaces the old line
        assert_eq!(g.moves.len(), 2);
        assert_eq!(g.moves[1].san, "c5");
        g.undo(1);
        assert_eq!(g.moves.len(), 1);
        assert!(g.at_head());
    }

    #[test]
    fn book_applies_only_to_the_standard_start() {
        assert!(Game::new().from_standard_start());
        assert!(!Game::from_fen("4k3/8/8/8/8/8/4P3/4K3 w - - 0 1").unwrap().from_standard_start());
    }

    #[test]
    fn pgn_round_trip() {
        let mut g = Game::new();
        for u in ["e2e4", "e7e5", "g1f3", "b8c6", "f1b5", "a7a6"] {
            g.play_uci(u).unwrap();
        }
        let txt = g.pgn("Me", "Bot");
        assert!(txt.contains("1. e4 e5 2. Nf3 Nc6 3. Bb5 a6"));
        let h = Game::from_pgn(&txt).unwrap();
        assert_eq!(h.moves.len(), 6);
        assert_eq!(h.moves[4].san, "Bb5");
        // comments, variations and annotations are skipped
        let h = Game::from_pgn("[Event \"x\"]\n\n1. e4 {best} e5 (1... c5 2. Nf3) 2. Nf3! $1 Nc6 1/2-1/2").unwrap();
        assert_eq!(h.moves.len(), 4);
        let h = Game::from_pgn("[Result \"1-0\"]\n\n1. e4 e5 2. Nf3 Nc6 3. Bc4 Bc5 4. 0-0 1-0\n\n[Event \"next\"]\n[FEN \"8/8/4k3/8/8/4K3/8/7R w - - 0 1\"]\n\n1. Rh2").unwrap();
        assert_eq!(h.moves.len(), 7);
        assert!(h.pgn("a", "b").contains("[Result \"1-0\"]"));
        let mut r = Game::new();
        for u in ["g1f3", "g8f6", "f3g1", "f6g8", "g1f3", "g8f6", "f3g1", "f6g8"] {
            r.play_uci(u).unwrap();
        }
        let mut c = Game::new();
        for u in ["e2e4", "d7d5", "e4d5"] {
            c.play_uci(u).unwrap();
        }
        assert_eq!(c.captured(shakmaty::Color::White), (vec![shakmaty::Role::Pawn], 1));
        assert_eq!(c.captured(shakmaty::Color::Black), (vec![], -1));
        let mut v = Game::new();
        v.variant = 1;
        for u in ["e2e4", "d7d5", "f1b5", "c7c6", "b5c6", "b8c6", "d1h5", "g8f6", "h5f7"] {
            v.play_uci(u).unwrap();
        }
        assert_eq!(v.end(), Some(End::Variant(shakmaty::Color::White)));
        assert!(v.pgn("a", "b").contains("[Result \"1-0\"]"));
        let mut h = Game::new();
        h.variant = 2;
        for u in ["e2e4", "a7a6", "e1e2", "a6a5", "e2e3", "a5a4", "e3d4"] {
            h.play_uci(u).unwrap();
        }
        assert_eq!(h.end(), Some(End::Variant(shakmaty::Color::White)));
        for id in 0..960 {
            assert!(Game::new_960(id).is_ok(), "{}", id);
        }
        let mut c = Game::new_960(518).unwrap();
        for u in ["e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f8c5", "e1h1"] {
            c.play_uci(u).unwrap();
        }
        assert!(c.moves[6].castle);
        assert_eq!(c.moves[6].uci, "e1h1");
        assert!(r.claim_draw());
        assert_eq!(r.end(), Some(End::ThreefoldClaim));
        let h = Game::from_pgn("1. e4 ; this is a comment\ne5 2. Nf3").unwrap();
        assert_eq!(h.moves.len(), 3);
        assert!(Game::from_pgn("1... e5").is_err()); // Black cannot move first here
        assert!(Game::from_pgn("hello").is_err());
    }

    #[test]
    fn variant_games_survive_saving() {
        for id in 0..960 {
            let mut g = Game::new_960(id).unwrap();
            g.play_uci("e2e4").unwrap();
            let h = Game::from_pgn(&g.pgn("a", "b")).unwrap_or_else(|e| panic!("{}: {}", id, e));
            assert_eq!((h.variant, h.moves.len()), (3, 1), "{}", id);
        }
        let mut c = Game::new_960(518).unwrap();
        for u in ["e2e4", "e7e5", "g1f3", "b8c6", "f1c4", "f8c5", "e1h1"] {
            c.play_uci(u).unwrap();
        }
        assert_eq!(Game::from_pgn(&c.pgn("a", "b")).unwrap().moves[6].uci, "e1h1");
        for variant in [1, 2] {
            let mut v = Game::new();
            v.variant = variant;
            v.play_uci("e2e4").unwrap();
            assert_eq!(Game::from_pgn(&v.pgn("a", "b")).unwrap().variant, variant);
        }
    }

    #[test]
    fn variants_keep_going_with_little_material() {
        let mut g = Game::from_fen("4k3/8/8/8/8/8/8/4KB2 w - - 0 1").unwrap();
        assert_eq!(g.end(), Some(End::Insufficient));
        g.variant = 1;
        assert_eq!(g.end(), None);
        g.variant = 2;
        assert_eq!(g.end(), None);
    }

    #[test]
    fn fen_is_completed_and_validated() {
        assert!(parse_fen("8/8/8/4k3/8/8/8/4K3 b").is_ok());
        assert!(parse_fen("garbage").is_err());
        assert!(parse_fen("8/8/8/8/8/8/8/8 w - - 0 1").is_err()); // no kings
    }

    #[test]
    fn pv_becomes_san() {
        let v = pv_to_san(START_FEN, &["e2e4".into(), "e7e5".into(), "g1f3".into()], 8);
        assert_eq!(v, ["e4", "e5", "Nf3"]);
    }
}
