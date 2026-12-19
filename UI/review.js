// Move classification ("game review") — pure logic, no DOM.
//
// Every score is converted to a win percentage (0..100) with the same logistic
// curve Lichess uses, and a move is judged by how many win-percentage points it
// gives away compared with the engine's best move. That is why the same
// centipawn loss counts for much less when the position is already decided.
//
// The thresholds below follow the widely used "expected points" scale
// (excellent ≤ 2, good ≤ 5, inaccuracy ≤ 10, mistake ≤ 20, blunder > 20).
// Brilliant / great / miss / missed-win are heuristics — there is no official
// formula for them — so every number is in CFG and easy to tune.

import { Chess } from './vendor/chess.js'

export const GRADES = {
  brilliant:  { icon: 'brilliant',  sym: '‼',  cls: 'brill',  color: '#27c2a3' },
  great:      { icon: 'great',      sym: '!',  cls: 'great',  color: '#749abf' },
  best:       { icon: 'best',       sym: '★',  cls: 'best',   color: '#81b64c' },
  excellent:  { icon: 'excellent',  sym: '👍', cls: 'excel',  color: '#81b64c' },
  good:       { icon: 'good',       sym: '✓',  cls: 'good',   color: '#77925f' },
  book:       { icon: 'book',       sym: '📖', cls: 'book',   color: '#d5a47c' },
  forced:     { icon: 'forced',     sym: '→',  cls: 'forced', color: '#95af8a' },
  inaccuracy: { icon: 'inaccuracy', sym: '?!', cls: 'inacc',  color: '#f8c631' },
  mistake:    { icon: 'mistake',    sym: '?',  cls: 'mist',   color: '#ffa459' },
  miss:       { icon: 'miss',       sym: '✕',  cls: 'miss',   color: '#ff7769' },
  blunder:    { icon: 'blunder',    sym: '??', cls: 'blun',   color: '#fa412d' },
  missedwin:  { icon: 'missedwin',  sym: '−',  cls: 'mwin',   color: '#dbac16' }
}
// order used by the report table (best news first)
export const GRADE_ORDER = ['brilliant', 'great', 'best', 'excellent', 'good', 'book', 'forced', 'inaccuracy', 'mistake', 'miss', 'blunder', 'missedwin']

export const CFG = {
  bestEps: 0.4,            // within this many win-% points of the best move = "best"
  excellent: 2, good: 5, inaccuracy: 10, mistake: 20,
  greatGap: 12,            // best move beats the runner-up by this much → "great" (only good move)
  brilliantMinAfter: 45,   // a sacrifice must leave the mover at least this well off …
  brilliantMaxAlt: 90,     // … and not be needed when another (quiet) move already wins
  minSacrifice: 2,         // pawns' worth of material given up (a minor piece or an exchange)
  missPrev: 10,            // the opponent's last move lost at least this much …
  missMin: 6,              // … and this move gave away at least this much of it → "miss"
  missedWinBefore: 80,     // clearly winning before the move …
  missedWinAfter: 62,      // … no longer clearly winning after it …
  missedWinDrop: 12        // … and the drop was at least this big → "missed win"
}

/* ---------------- scores ---------------- */

// centipawn-like number from the side-to-move's point of view; mate scores map to ±30000
export function scoreCp(line) {
  if (!line) return null
  if (line.mate !== undefined && line.mate !== null) return line.mate > 0 ? 30000 - line.mate * 100 : -30000 - line.mate * 100
  return line.cp === undefined || line.cp === null ? 0 : line.cp
}

export function winPct(cp) {
  return 50 + 50 * (2 / (1 + Math.exp(-0.00368208 * cp)) - 1)
}

export function lineWin(line) {
  const cp = scoreCp(line)
  return cp === null ? null : winPct(cp)
}

// Win % for `color` from an evaluation record
// { turn, depth, lines:[{multipv,cp,mate,pv}], terminal?: 'mate'|'draw' }
export function evalWin(ev, color) {
  if (!ev) return null
  if (ev.terminal === 'draw') return 50
  let w
  if (ev.terminal === 'mate') w = 0 // the side to move has been checkmated
  else {
    const l = ev.lines && ev.lines[0]
    if (!l) return null
    w = lineWin(l)
  }
  return ev.turn === color ? w : 100 - w
}

/* ---------------- helpers on positions ---------------- */

const VAL = { p: 1, n: 3, b: 3, r: 5, q: 9, k: 0 }

function material(game, color) {
  let s = 0
  for (const row of game.board()) for (const sq of row) if (sq && sq.color === color) s += VAL[sq.type]
  return s
}

export function uciOf(m) {
  return m.from + m.to + (m.promotion || '')
}

// Did the mover give up real material that the engine's own line never wins back?
export function isSacrifice(m, evB, cfg = CFG) {
  if (!evB || !evB.lines) return false
  const uci = uciOf(m)
  const line = evB.lines.find(l => l.pv && l.pv[0] === uci)
  if (!line || !line.pv || line.pv.length < 2) return false
  const mating = line.mate !== undefined && line.mate !== null && line.mate > 0
  if (!mating && line.pv.length < 4) return false // too short to be sure nothing is recaptured
  let g
  try { g = new Chess(m.before) } catch (e) { return false }
  const me = m.color, opp = me === 'w' ? 'b' : 'w'
  const base = material(g, me) - material(g, opp)
  const diffs = []
  for (const u of line.pv.slice(0, 6)) {
    try { g.move({ from: u.slice(0, 2), to: u.slice(2, 4), promotion: u.length > 4 ? u[4] : undefined }) } catch (e) { break }
    diffs.push(material(g, me) - material(g, opp) - base)
  }
  if (diffs.length < 2) return false
  const down = d => d <= -cfg.minSacrifice
  if (!down(diffs[1])) return false // nothing is lost after the opponent's reply
  if (mating) return true // a sacrifice that leads to mate
  let last = diffs.length - 1
  if (last % 2 === 0) last-- // look at a point right after an opponent move
  return last >= 3 && down(diffs[last])
}

export function legalCount(fen) {
  try { return new Chess(fen).moves().length } catch (e) { return 99 }
}

/* ---------------- classification ---------------- */

// How many win-% points `m` gave away relative to the best move.
export function moveLoss(m, evB, evA) {
  if (!evB || !evB.lines || !evB.lines.length) return null
  const mover = m.color
  const best = evB.lines[0]
  const wBest = lineWin(best)
  if (wBest === null) return null
  const uci = uciOf(m)
  const isTop = !!(best.pv && best.pv[0] === uci)
  const playedLine = evB.lines.find(l => l.pv && l.pv[0] === uci)
  let wPlayed
  if (isTop) wPlayed = wBest
  else {
    const wAfter = evA ? evalWin(evA, mover) : null
    const wLine = playedLine ? lineWin(playedLine) : null
    // prefer the search of the resulting position when it is at least as deep
    if (wAfter !== null && (wLine === null || (evA.depth || 0) >= (evB.depth || 0))) wPlayed = wAfter
    else wPlayed = wLine
  }
  if (wPlayed === null || wPlayed === undefined) return null
  return { loss: Math.max(0, wBest - wPlayed), wBest, wPlayed, isTop }
}

// ctx: { isBook, legalBefore, evB, evA, prevLoss, isRecapture, sacrifice }
export function classifyMove(m, ctx, cfg = CFG) {
  if (ctx.isBook) return { key: 'book', loss: 0 }
  if (ctx.legalBefore === 1) return { key: 'forced', loss: 0 }
  const L = moveLoss(m, ctx.evB, ctx.evA)
  if (!L) return null
  const { loss, wBest, wPlayed, isTop } = L
  // the best move OTHER than the one that was played (the runner-up if it was the top move)
  const uci = uciOf(m)
  const alt = ctx.evB.lines.find(l => !(l.pv && l.pv[0] === uci))
  const wAlt = alt ? lineWin(alt) : null
  let key
  if (wBest >= cfg.missedWinBefore && wPlayed <= cfg.missedWinAfter && loss >= cfg.missedWinDrop) key = 'missedwin'
  else if (isTop || loss <= cfg.bestEps) {
    const mates = !!(ctx.evA && ctx.evA.terminal) // delivering checkmate is simply "best"
    if (!mates && ctx.sacrifice && wPlayed >= cfg.brilliantMinAfter && (wAlt === null || wAlt <= cfg.brilliantMaxAlt)) key = 'brilliant'
    else if (!mates && !ctx.isRecapture && wAlt !== null && wBest - wAlt >= cfg.greatGap) key = 'great'
    else key = 'best'
  } else if (ctx.prevLoss !== null && ctx.prevLoss !== undefined && ctx.prevLoss >= cfg.missPrev && loss >= cfg.missMin && loss <= cfg.mistake) key = 'miss'
  else if (loss <= cfg.excellent) key = 'excellent'
  else if (loss <= cfg.good) key = 'good'
  else if (loss <= cfg.inaccuracy) key = 'inaccuracy'
  else if (loss <= cfg.mistake) key = 'mistake'
  else key = 'blunder'
  return { key, loss, wBest, wPlayed }
}

/* ---------------- accuracy & summary ---------------- */

export function moveAccuracy(loss) {
  const a = 103.1668 * Math.exp(-0.04354 * loss) - 3.1669
  return Math.max(0, Math.min(100, a))
}

// moves: [{color, grade:{key,loss}}]
export function summarize(moves) {
  const out = { w: { acc: null, n: 0, counts: {} }, b: { acc: null, n: 0, counts: {} } }
  const sums = { w: 0, b: 0 }
  for (const m of moves) {
    if (!m.grade) continue
    const side = out[m.color]
    side.counts[m.grade.key] = (side.counts[m.grade.key] || 0) + 1
    if (m.grade.key === 'book' || m.grade.key === 'forced') continue
    sums[m.color] += moveAccuracy(m.grade.loss || 0)
    side.n++
  }
  for (const c of ['w', 'b']) out[c].acc = out[c].n ? sums[c] / out[c].n : null
  return out
}

// White's win % after every position (index 0 = start) for the evaluation graph
export function winSeries(fens, getEval) {
  return fens.map(f => {
    const ev = getEval(f)
    const w = ev ? evalWin(ev, 'w') : null
    return w === null || w === undefined ? null : w
  })
}
