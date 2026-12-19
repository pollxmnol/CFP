import { Chess } from './vendor/chess.js'
import { makeT } from './i18n.js'
import * as R from './review.js'
import { EngineClient, fetchStatus, runBench, getJSON } from './engine.js'
import { Sounds, soundFor } from './sound.js'

/* ======================================================================
   CFP — chess for PC · user interface
   Sections: state · performance profiles · evaluation cache · board ·
   panels · live analysis · move grading · input (click + drag) · game
   flow · review · play vs bot · openings · settings · boot
   ====================================================================== */

let LANG = 'ar'
const T = makeT(() => LANG)
const $ = s => document.querySelector(s)
const esc = s => String(s).replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]))
const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v))
const FILES = ['a', 'b', 'c', 'd', 'e', 'f', 'g', 'h']
const START = 'rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1'
const PIECE_CODES = ['wp', 'wn', 'wb', 'wr', 'wq', 'wk', 'bp', 'bn', 'bb', 'br', 'bq', 'bk']

/* ---------------- bots (pictures come from the Bots folder) ---------------- */
const COUNTRY = { us: '🇺🇸', pt: '🇵🇹', th: '🇹🇭', se: '🇸🇪', ie: '🇮🇪', eg: '🇪🇬', es: '🇪🇸', in: '🇮🇳',
  ar: '🇦🇷', am: '🇦🇲', ro: '🇷🇴', nl: '🇳🇱', cz: '🇨🇿', fi: '🇫🇮', mx: '🇲🇽', fr: '🇫🇷',
  de: '🇩🇪', no: '🇳🇴', at: '🇦🇹', ua: '🇺🇦', rs: '🇷🇸', kr: '🇰🇷', jp: '🇯🇵', gb: '🇬🇧', it: '🇮🇹',
  br: '🇧🇷', ca: '🇨🇦', cn: '🇨🇳', ru: '🇷🇺', tr: '🇹🇷', sa: '🇸🇦', ma: '🇲🇦', dz: '🇩🇿', tn: '🇹🇳' }
const cap = s => s.charAt(0).toUpperCase() + s.slice(1)
let BOTS = []

// File name convention: bot-<level>-<agg|def>-<name>-<country>.svg  (everything but the name is optional)
// An optional Bots/bots.json can override name / elo / level / style per file.
function parseBot(file, meta) {
  const id = file.replace(/\.[^.]+$/, '')
  const tk = id.split('-').filter(Boolean)
  if (tk[0] === 'bot') tk.shift()
  let level = 5, style = 'neutral', country = ''
  if (tk[0] && /^\d+$/.test(tk[0])) level = parseInt(tk.shift(), 10)
  if (tk[0] === 'agg' || tk[0] === 'def') style = tk.shift()
  if (tk.length >= 2 && COUNTRY[tk[tk.length - 1]]) country = tk.pop()
  const name = tk.length ? tk.map(cap).join(' ') : 'Bot'
  const bot = { id, level, style, name, country, elo: 1320 + (Math.min(level, 10) - 1) * 165, file: '/Bots/' + encodeURIComponent(file) }
  const o = meta && meta[file]
  if (o && typeof o === 'object') {
    if (o.name) bot.name = String(o.name)
    if (o.level) bot.level = clamp(parseInt(o.level, 10) || bot.level, 1, 20)
    if (o.style) bot.style = String(o.style)
    if (o.country) bot.country = String(o.country)
    bot.elo = o.elo ? clamp(parseInt(o.elo, 10) || bot.elo, 800, 3500) : 1320 + (Math.min(bot.level, 10) - 1) * 165
  }
  return bot
}

/* ---------------- state ---------------- */
const DEFAULTS = {
  mode: 'auto',            // auto | quick | balanced | deep | custom
  depth: 22, multipv: 3, threads: 0, hash: 128, syzygy: '',
  boardTheme: 'sage', pieceStyle: 'classic',
  sound: true, volume: 70, liveIcons: true
}
const S = {
  rootFen: START,
  moves: [],          // {san,from,to,promotion,before,after,color,piece,captured,flags,over,grade}
  viewIdx: 0,
  flipped: false,
  bestLine: null,
  lines: [],
  pendingFrom: null,
  playing: false,
  bot: null,
  playerColor: 'w',
  thinking: false,
  analysingAll: false,
  reviewCancel: false,
  paused: false,
  gameId: 0,
  device: null,       // {tier, nps, cpus, ramMB}
  report: null,       // last full-game review: {kind}
  settings: { ...DEFAULTS }
}
const SYS = { cpus: 4, ramMB: 0, maxHash: 1024, enginesDir: '', engineName: '' }
let viewGame = new Chess(START)
const engine = new EngineClient()
const sounds = new Sounds()

/* ---------------- performance profiles ----------------
   quick    – light on CPU / memory, shallow but instant analysis
   balanced – good default for most PCs
   deep     – most of the machine, deep search, game review verifies critical moves
   auto     – picks quick or balanced from the one-off device speed test            */
function pct(p) { return clamp(Math.round(SYS.cpus * p), 1, 64) }
function hashFor(mb) { return clamp(mb, 16, Math.max(16, SYS.maxHash || 1024)) }
function modeParams(mode) {
  const ram = SYS.ramMB || 8192
  if (mode === 'quick') {
    return { depth: 14, multipv: 2, show: 1, movetime: 900, threads: pct(0.25), hash: hashFor(32), playDepth: 10,
      gradeDepth: 10, gradeMovetime: 250, review: { depth: 12, multipv: 2, movetime: 220 } }
  }
  if (mode === 'deep') {
    return { depth: 28, multipv: 3, show: 3, movetime: 15000, threads: clamp(SYS.cpus - 1, 1, 32), hash: hashFor(Math.min(1024, Math.round(ram / 8))), playDepth: 16,
      gradeDepth: 14, gradeMovetime: 700, review: { depth: 24, multipv: 3, movetime: 6000, verify: true } }
  }
  return { depth: 20, multipv: 2, show: 2, movetime: 4000, threads: pct(0.5), hash: hashFor(Math.min(128, Math.round(ram / 16))), playDepth: 13,
    gradeDepth: 12, gradeMovetime: 400, review: { depth: 16, multipv: 2, movetime: 900 } }
}
function effectiveMode() {
  const m = S.settings.mode
  if (m === 'auto') return S.device ? ({ low: 'quick', mid: 'balanced', high: 'balanced' }[S.device.tier] || 'balanced') : 'balanced'
  return m
}
function profile() {
  const st = S.settings, mode = effectiveMode()
  if (mode === 'custom') {
    const base = modeParams('balanced')
    const depth = clamp(parseInt(st.depth, 10) || 20, 6, 60), mpv = clamp(parseInt(st.multipv, 10) || 2, 1, 6)
    return { ...base, mode, depth, multipv: Math.max(2, mpv), show: mpv, movetime: 0,
      threads: st.threads > 0 ? clamp(st.threads, 1, 64) : base.threads, hash: st.hash > 0 ? hashFor(st.hash) : base.hash, playDepth: Math.min(depth, 14) }
  }
  return { ...modeParams(mode), mode }
}

/* ---------------- evaluation cache (fen -> engine result) ---------------- */
const EV = new Map()
const getEval = fen => EV.get(fen) || null
function putEval(fen, res) {
  if (!res || !res.lines || !res.lines.length) return
  const lines = res.lines.map(l => ({ multipv: l.multipv, cp: l.cp, mate: l.mate, depth: l.depth, wdl: l.wdl, nps: l.nps, pv: (l.pv || []).slice(0, 12) }))
    .sort((a, b) => a.multipv - b.multipv)
  const depth = res.depth || lines[0].depth || 0
  const cur = EV.get(fen)
  if (cur && (cur.depth > depth || (cur.depth === depth && cur.lines.length >= lines.length))) {
    if (res.complete) cur.complete = true
    return
  }
  EV.set(fen, { turn: fen.split(' ')[1], depth, lines, complete: !!res.complete })
  if (EV.size > 5000) { let n = 1000; for (const k of EV.keys()) { EV.delete(k); if (--n <= 0) break } }
}
const hasEval = (fen, depth) => { const e = EV.get(fen); return !!(e && e.depth >= depth) }

// the evaluation record of the position AFTER a move (real analysis, or a terminal result)
function evalAfter(m) {
  if (m.over) return { turn: m.color === 'w' ? 'b' : 'w', terminal: m.over, depth: 99, lines: [] }
  return getEval(m.after)
}

/* ---------------- position helpers ---------------- */
function rebuildView() {
  viewGame = new Chess(S.rootFen)
  for (let i = 0; i < S.viewIdx; i++) {
    const m = S.moves[i]
    viewGame.move({ from: m.from, to: m.to, promotion: m.promotion || undefined })
  }
  return viewGame
}
const fenOfView = () => viewGame.fen()
const overOf = g => (g.isCheckmate() ? 'mate' : g.isDraw() ? 'draw' : null)
const legalMovesOf = fen => R.legalCount(fen)

// a move record, as stored in S.moves
function moveRecord(mv, before, gameAfter) {
  return { san: mv.san, from: mv.from, to: mv.to, promotion: mv.promotion, before, after: gameAfter.fen(),
    color: mv.color, piece: mv.piece, captured: mv.captured, flags: mv.flags, over: overOf(gameAfter), grade: null }
}

/* ======================================================================
   BOARD  — 64 square elements are created once and only changed when the
   position changes (no innerHTML rebuild), pieces are preloaded images.
   ====================================================================== */
const boardEl = $('#board'), arrowsEl = $('#arrows'), badgeEl = $('#badge'), wrapEl = $('#boardWrap')
const squares = []
let customPieces = {}, customBoardImg = ''

function loadCustomAssets() {
  try { customPieces = JSON.parse(localStorage.getItem('cfp-custom-pieces') || '{}') } catch (e) { customPieces = {} }
  customBoardImg = localStorage.getItem('cfp-custom-board') || ''
}
function pieceSrc(code) {
  if ((S.settings.pieceStyle || 'classic') === 'custom' && customPieces[code]) return customPieces[code]
  return '/Pieces/' + code + '.svg'
}
function pieceClass() {
  const st = S.settings.pieceStyle
  return 'piece' + (st === 'mono' || st === 'neon' ? ' pstyle-' + st : '')
}
function preloadPieces() { for (const c of PIECE_CODES) { const i = new Image(); i.src = '/Pieces/' + c + '.svg' } }

function initBoard() {
  const frag = document.createDocumentFragment()
  for (let i = 0; i < 64; i++) {
    const el = document.createElement('div')
    el.className = 'sq'
    el._name = ''; el._piece = ''; el._flags = ''; el._img = null; el._dot = null
    frag.appendChild(el)
    squares.push(el)
  }
  boardEl.appendChild(frag)
}

function setPiece(el, code) {
  el._piece = code
  let img = el._img
  if (!code) { if (img) { img.remove(); el._img = null } return }
  if (!img) {
    img = document.createElement('img')
    img.alt = ''; img.draggable = false
    el.insertBefore(img, el.firstChild)
    el._img = img
  }
  img.className = pieceClass()
  img.style.transform = ''
  img.src = pieceSrc(code)
}
function applyPieceStyle() { for (const el of squares) if (el._piece) setPiece(el, el._piece) }

function applyBoardTheme() {
  const theme = S.settings.boardTheme || 'sage'
  document.documentElement.setAttribute('data-board', theme)
  wrapEl.style.backgroundImage = (theme === 'custom' && customBoardImg) ? `url(${customBoardImg})` : ''
}

function findKing(g, color) {
  for (const row of g.board()) for (const sq of row) if (sq && sq.type === 'k' && sq.color === color) return sq.square
  return null
}
function canMoveNow() {
  if (S.analysingAll || S.thinking) return false
  if (S.playing && viewGame.turn() !== S.playerColor) return false
  return !viewGame.isGameOver()
}
const cellOf = name => {
  const f = FILES.indexOf(name[0]), r = parseInt(name[1], 10)
  return { col: S.flipped ? 7 - f : f, row: S.flipped ? r - 1 : 8 - r }
}

function renderBoard(slide) {
  if (ED.on) { renderEditorBoard(); return }
  const flipped = S.flipped, turn = viewGame.turn()
  const lastMove = S.viewIdx > 0 ? S.moves[S.viewIdx - 1] : null
  const checked = viewGame.isCheck() ? findKing(viewGame, turn) : null
  const legal = S.pendingFrom ? viewGame.moves({ square: S.pendingFrom, verbose: true }) : []
  const targets = new Map(legal.map(m => [m.to, m]))
  const canPlay = canMoveNow()
  for (let i = 0; i < 64; i++) {
    const r = i >> 3, c = i & 7
    const file = flipped ? 7 - c : c, rank = flipped ? r + 1 : 8 - r
    const name = FILES[file] + rank
    const el = squares[i]
    if (el._name !== name) {
      el._name = name
      el.dataset.sq = name
      el.classList.toggle('light', (file + rank) % 2 === 0)
      el.classList.toggle('dark', (file + rank) % 2 !== 0)
      if (r === 7) { if (!el._cf) { el._cf = document.createElement('span'); el._cf.className = 'coord f'; el.appendChild(el._cf) } el._cf.textContent = name[0] }
      if (c === 0) { if (!el._cr) { el._cr = document.createElement('span'); el._cr.className = 'coord r'; el.appendChild(el._cr) } el._cr.textContent = name[1] }
    }
    const piece = viewGame.get(name)
    const code = piece ? piece.color + piece.type : ''
    if (el._piece !== code) setPiece(el, code)
    const sel = S.pendingFrom === name
    const last = !!lastMove && (lastMove.from === name || lastMove.to === name)
    const chk = checked === name
    const tg = targets.get(name)
    const isCap = !!tg && (!!piece || (tg.flags && tg.flags.includes('e')))
    const own = canPlay && !!piece && piece.color === turn
    const flags = (sel ? 's' : '') + (last ? 'l' : '') + (chk ? 'c' : '') + (tg ? 't' : '') + (isCap ? 'x' : '') + (own ? 'o' : '')
    if (el._flags !== flags) {
      el._flags = flags
      el.classList.toggle('sel', sel)
      el.classList.toggle('last', last)
      el.classList.toggle('check', chk)
      el.classList.toggle('cap', isCap)
      el.classList.toggle('own', own)
      if (tg && !el._dot) { el._dot = document.createElement('span'); el._dot.className = 'dotm'; el.appendChild(el._dot) }
      if (!tg && el._dot) { el._dot.remove(); el._dot = null }
    }
  }
  const turnEl = $('#turnTxt')
  if (turnEl) turnEl.textContent = turn === 'w' ? T('white') : T('black')
  $('#evalbar').classList.toggle('flip', flipped)
  renderArrows()
  renderBadge()
  if (slide) slidePiece(slide.from, slide.to)
}

// glide the piece that just moved from its old square to its new one
function slidePiece(from, to) {
  if (window.matchMedia && matchMedia('(prefers-reduced-motion: reduce)').matches) return
  const toEl = squares.find(e => e._name === to), fromEl = squares.find(e => e._name === from)
  if (!toEl || !fromEl || !toEl._img) return
  const size = boardEl.clientWidth / 8
  const a = squares.indexOf(fromEl), b = squares.indexOf(toEl)
  const dx = ((a & 7) - (b & 7)) * size, dy = ((a >> 3) - (b >> 3)) * size
  const img = toEl._img
  img.classList.remove('slide')
  img.style.transform = `translate(${dx}px,${dy}px)`
  void img.offsetWidth
  img.classList.add('slide')
  img.style.transform = 'translate(0,0)'
  setTimeout(() => { img.classList.remove('slide'); img.style.transform = '' }, 200)
}

/* ---- move-quality icon: sits on the top-right corner of the square the move landed on ---- */
let badgeKey = ''
function renderBadge() {
  const m = S.viewIdx > 0 ? S.moves[S.viewIdx - 1] : null
  if (!m || !m.grade || !S.settings.liveIcons) { badgeEl.hidden = true; badgeKey = ''; return }
  const info = R.GRADES[m.grade.key]
  if (!info) { badgeEl.hidden = true; return }
  const { col, row } = cellOf(m.to)
  const size = 5.8 // % of the board width — keep in sync with .badge in style.css
  badgeEl.style.left = ((col + 1) * 12.5 - size - 0.7) + '%'
  badgeEl.style.top = (row * 12.5 + 0.7) + '%'
  if (badgeEl.dataset.k !== m.grade.key) { badgeEl.dataset.k = m.grade.key; badgeEl.src = '/Icons/' + info.icon + '.svg' }
  badgeEl.alt = T('g_' + m.grade.key)
  badgeEl.title = T('g_' + m.grade.key)
  badgeEl.hidden = false
  const key = m.grade.key + '|' + m.to + '|' + S.viewIdx + '|' + S.gameId
  if (key !== badgeKey) {
    badgeKey = key
    badgeEl.classList.remove('pop'); void badgeEl.offsetWidth; badgeEl.classList.add('pop')
  }
}
badgeEl.onerror = () => { badgeEl.hidden = true }

/* ---- engine arrows ---- */
function renderArrows() {
  arrowsEl.innerHTML = ''
  const pv = S.bestLine ? S.bestLine.pv : null
  if (!pv || !pv.length) return
  let html = ''
  const n = Math.min(2, pv.length)
  for (let i = 0; i < n; i++) {
    const uci = pv[i]
    if (!uci || uci.length < 4) continue
    const from = sqCenter(uci.slice(0, 2)), to = sqCenter(uci.slice(2, 4))
    if (!from || !to) continue
    html += arrowSvg(from, to, i === 0 ? '#5aa9ff' : '#8fd18f', i === 0 ? 0.85 : 0.42, i === 0 ? 20 : 14)
  }
  arrowsEl.innerHTML = html
}
function sqCenter(sq) {
  if (!sq || sq.length !== 2) return null
  let f = FILES.indexOf(sq[0]), r = parseInt(sq[1], 10) - 1
  if (f < 0 || r < 0) return null
  if (S.flipped) { f = 7 - f; r = 7 - r }
  return { x: f * 100 + 50, y: (7 - r) * 100 + 50 }
}
function arrowSvg(a, b, color, op, w) {
  const dx = b.x - a.x, dy = b.y - a.y
  const len = Math.hypot(dx, dy) || 1
  const ux = dx / len, uy = dy / len
  const head = 34
  const ex = b.x - ux * head * 0.55, ey = b.y - uy * head * 0.55
  const px = -uy, py = ux, hw = head * 0.55
  const p1 = `${b.x - ux * 6},${b.y - uy * 6}`, p2 = `${ex + px * hw},${ey + py * hw}`, p3 = `${ex - px * hw},${ey - py * hw}`
  return `<line x1="${a.x}" y1="${a.y}" x2="${ex}" y2="${ey}" stroke="${color}" stroke-width="${w}" stroke-linecap="round" opacity="${op}"/>` +
    `<polygon points="${p1} ${p2} ${p3}" fill="${color}" opacity="${op}"/>`
}

/* ======================================================================
   PANELS
   ====================================================================== */
const gradeIcon = (key, cls = 'gi') => {
  const g = R.GRADES[key]
  return g ? `<img class="${cls}" src="/Icons/${g.icon}.svg" alt="${esc(g.sym)}" title="${esc(T('g_' + key))}" draggable="false" onerror="this.replaceWith(document.createTextNode('${g.sym}'))">` : ''
}

const movesCache = { game: -1, n: -1 }
function moveItemHtml(m, i) {
  const no = Math.floor(i / 2) + 1
  const showNo = i % 2 === 0 ? `<span class="no">${no}.</span>` : `<span class="no">${no}…</span>`
  const g = m.grade && S.settings.liveIcons ? gradeIcon(m.grade.key) : ''
  return `<div class="mv" data-i="${i}">${showNo}<span>${esc(m.san)}</span>${g}</div>`
}
function renderMoves(force = false) {
  const el = $('#moves')
  // long games: append the new plies instead of rebuilding the whole list
  const append = !force && movesCache.game === S.gameId && movesCache.n <= S.moves.length && el.childElementCount === movesCache.n
  if (!append) {
    el.innerHTML = S.moves.map(moveItemHtml).join('')
  } else if (movesCache.n < S.moves.length) {
    const html = []
    for (let i = movesCache.n; i < S.moves.length; i++) html.push(moveItemHtml(S.moves[i], i))
    el.insertAdjacentHTML('beforeend', html.join(''))
  }
  movesCache.game = S.gameId; movesCache.n = S.moves.length
  const prev = el.querySelector('.mv.cur')
  if (prev) prev.classList.remove('cur')
  const cur = S.viewIdx > 0 ? el.querySelector(`.mv[data-i="${S.viewIdx - 1}"]`) : null
  if (cur) { cur.classList.add('cur'); cur.scrollIntoView({ block: 'nearest', inline: 'nearest' }) }
  renderReviewStrip()
  updateGraphMarker()
  renderExplorerIfActive()
}
// one move just got its grade: swap only that chip's icon
function updateMoveIcon(i) {
  const el = $('#moves').querySelector(`.mv[data-i="${i}"]`)
  const m = S.moves[i]
  if (!el || !m) return
  const old = el.querySelector('.gi'); if (old) old.remove()
  if (m.grade && S.settings.liveIcons) el.insertAdjacentHTML('beforeend', gradeIcon(m.grade.key))
}

function renderReviewStrip() {
  const el = $('#reviewStrip')
  const m = S.viewIdx > 0 ? S.moves[S.viewIdx - 1] : null
  if (!m || !m.grade || !S.settings.liveIcons) { el.hidden = true; return }
  const g = m.grade, info = R.GRADES[g.key]
  let extra = ''
  if (g.bestSan && ['inaccuracy', 'mistake', 'miss', 'blunder', 'missedwin'].includes(g.key)) extra = ` <span class="sub2">· ${esc(T('bestWas', { san: g.bestSan }))}</span>`
  el.innerHTML = `${gradeIcon(g.key, 'gi')}<span><b style="color:${info.color}">${esc(m.san)}</b> — ${esc(T('g_' + g.key))}${extra}</span>`
  el.hidden = false
}

function whiteScoreFromLine(l) {
  const turn = l.turn || viewGame.turn()
  let s
  if (l.mate !== undefined && l.mate !== null) s = l.mate > 0 ? 100000 - l.mate * 100 : -100000 - l.mate * 100
  else s = l.cp || 0
  return turn === 'w' ? s : -s
}
// score text from WHITE's point of view (the engine reports it from the side to move)
function fmtScore(l) {
  if (!l) return '—'
  const turn = l.turn || viewGame.turn()
  if (l.terminal) return l.terminal === 'draw' ? '½-½' : (turn === 'w' ? '0-1' : '1-0')
  if (l.mate !== undefined && l.mate !== null) { const m = turn === 'w' ? l.mate : -l.mate; return (m > 0 ? '+M' : '-M') + Math.abs(m) }
  const v = (l.cp || 0) / 100 * (turn === 'w' ? 1 : -1)
  return (v > 0 ? '+' : '') + v.toFixed(2)
}
function renderEvalBar() {
  const cp = S.bestLine ? whiteScoreFromLine(S.bestLine) : 0
  const p = 50 + 50 * Math.tanh(cp / 420)
  const fill = $('#evalfill')
  fill.style.height = p + '%'
  fill.style.background = p > 50 ? 'linear-gradient(180deg,#f4f6f9,#cfd6e0)' : 'linear-gradient(180deg,#5b6474,#39404d)'
}

const pvCache = new Map()
function pvToSan(fen, pv, max) {
  const key = fen + '|' + pv.slice(0, max).join(' ')
  if (pvCache.has(key)) return pvCache.get(key)
  const out = []
  try {
    const g = new Chess(fen)
    for (const uci of pv.slice(0, max)) {
      if (!uci || uci.length < 4) break
      const mv = g.move({ from: uci.slice(0, 2), to: uci.slice(2, 4), promotion: uci.length > 4 ? uci[4] : undefined })
      if (!mv) break
      out.push(mv.san)
    }
  } catch (e) { /* illegal PV tail: keep what we have */ }
  if (pvCache.size > 600) pvCache.clear()
  pvCache.set(key, out)
  return out
}

function renderLines() {
  const el = $('#lines'), hint = $('#analysisHint')
  if (!S.lines.length) { el.innerHTML = ''; hint.hidden = false; return }
  hint.hidden = true
  const turn = viewGame.turn(), fen = fenOfView()
  el.innerHTML = S.lines.map((l, i) => {
    let disp
    if (l.mate !== undefined && l.mate !== null) disp = (l.mate > 0 ? '+M' : '-M') + Math.abs(l.mate)
    else { const v = (l.cp || 0) / 100 * (turn === 'w' ? 1 : -1); disp = (v > 0 ? '+' : '') + v.toFixed(2) }
    const good = (l.mate !== undefined && l.mate !== null) ? l.mate > 0 : l.cp > 0
    const san = pvToSan(fen, l.pv || [], 10)
    const pvHtml = san.length ? `<b>${esc(san[0])}</b> ${esc(san.slice(1).join(' '))}` : ''
    return `<div class="line ${i === 0 ? 'top' : ''}">
      <div class="idx">${i + 1}</div>
      <div class="evrow"><span class="ev ${good ? 'pos' : 'neg'}">${disp}</span><span class="dch">d${l.depth || 0}</span></div>
      <div class="pv">${pvHtml}</div>
      ${san.length ? `<button class="line-play" data-san="${esc(san[0])}" title="${esc(T('playMove'))}">▶</button>` : ''}
    </div>`
  }).join('')
}
$('#lines').addEventListener('click', e => {
  const b = e.target.closest('.line-play')
  if (!b || S.thinking || S.analysingAll) return
  doMoveSAN(b.dataset.san)
})

function renderResLine() {
  const P = profile()
  const modeName = { quick: T('modeQuickS'), balanced: T('modeBalancedS'), deep: T('modeDeepS'), custom: T('modeCustom') }[P.mode]
  const auto = S.settings.mode === 'auto' ? ` (${T('modeAutoS')})` : ''
  $('#resLine').innerHTML = `<bdi>${esc(modeName + auto)}</bdi> · <bdi>${P.threads} ${esc(T('threadsWord'))}</bdi> · <bdi dir="ltr">${P.hash} MB</bdi> · <bdi dir="ltr">d${P.depth}</bdi>`
  document.querySelectorAll('#modeBar button').forEach(b => {
    b.classList.toggle('active', b.dataset.mode === S.settings.mode)
    b.classList.toggle('eff', S.settings.mode === 'auto' && b.dataset.mode === P.mode)
  })
}

function setPill(state, text) {
  const dot = document.querySelector('#enginePill .dot')
  dot.classList.toggle('off', state === 'off')
  dot.classList.toggle('load', state === 'load')
  $('#engineName').textContent = text
}

/* ======================================================================
   LIVE ANALYSIS
   • results are cached per position, so stepping through a game costs nothing
   • a search stops by itself at the profile's depth / time limit
   • it is cancelled while the window is hidden, while the bot thinks, or
     while a full-game review runs
   ====================================================================== */
let liveJob = null, liveTimer = null, flushTimer = 0, lastFlush = 0
let lastErrToast = 0

function stopLive() {
  clearTimeout(liveTimer); liveTimer = null
  clearTimeout(flushTimer); flushTimer = 0
  if (liveJob) { liveJob.cancel(); liveJob = null }
  engine.cancelLive()
}
function requestLive(delay = 0) {
  clearTimeout(liveTimer)
  liveTimer = setTimeout(startLive, delay)
}
function clearEvalPanel() {
  S.lines = []; S.bestLine = null
  renderLines(); renderArrows(); renderEvalBar()
  for (const id of ['#depthTxt', '#evalTxt', '#npsTxt', '#wdlTxt']) $(id).textContent = '—'
}

function showEval(ev) {
  const P = profile()
  if (ev.terminal) {
    S.lines = []
    S.bestLine = { terminal: ev.terminal, turn: ev.turn, pv: [] }
    $('#depthTxt').textContent = '—'
    $('#evalTxt').textContent = fmtScore(S.bestLine)
    $('#npsTxt').textContent = '—'
    $('#wdlTxt').textContent = '—'
  } else {
    S.lines = ev.lines.slice(0, P.show).map(l => ({ ...l, turn: ev.turn }))
    const first = S.lines[0]
    S.bestLine = first
    $('#depthTxt').textContent = first.depth
    $('#evalTxt').textContent = fmtScore(first)
    $('#npsTxt').textContent = first.nps ? (first.nps / 1000).toFixed(0) + 'k' : '—'
    $('#wdlTxt').textContent = first.wdl ? first.wdl.map(x => (x / 10).toFixed(0) + '%').join(' / ') : '—'
  }
  renderLines(); renderEvalBar(); renderArrows()
}

const satisfied = (ev, target, P) => !!ev && ev.complete && (ev.depth >= target || (P.movetime > 0 && ev.capMs >= P.movetime))

function startLive() {
  liveTimer = null
  if (liveJob) { liveJob.cancel(); liveJob = null }
  if (S.thinking || S.analysingAll || S.paused) return
  const fen = fenOfView()
  const over = overOf(viewGame)
  if (over) { showEval({ turn: viewGame.turn(), terminal: over, lines: [] }); afterLive(); return }
  const P = profile()
  const target = S.playing ? P.playDepth : P.depth
  const cached = getEval(fen)
  if (cached) showEval(cached); else clearEvalPanel()
  if (satisfied(cached, target, P)) { afterLive(); return }
  const gid = S.gameId
  const opts = { depth: target, multipv: P.multipv, movetime: P.movetime, threads: P.threads, hash: P.hash, syzygy: S.settings.syzygy }
  liveJob = engine.live(fen, opts, {
    onInfo: map => {
      if (gid !== S.gameId) return
      const now = performance.now()
      const run = () => {
        flushTimer = 0; lastFlush = performance.now()
        if (fenOfView() !== fen) return
        const lines = [...map.values()].sort((a, b) => a.multipv - b.multipv)
        if (!lines.length) return
        putEval(fen, { depth: lines[0].depth, lines })
        const e = getEval(fen)
        if (e) showEval(e)
      }
      if (now - lastFlush > 90) run()
      else if (!flushTimer) flushTimer = setTimeout(run, 90)
    },
    onDone: res => {
      if (gid !== S.gameId || res.status === 'cancelled') return
      clearTimeout(flushTimer); flushTimer = 0
      if (res.status === 'error') { reportEngineError(res.error); return }
      putEval(fen, { depth: res.depth, lines: res.lines, complete: true })
      const e = getEval(fen)
      if (e && res.depth < target) e.capMs = P.movetime || 0
      if (fenOfView() === fen && e) { showEval(e); afterLive() }
    }
  })
}

function afterLive() {
  if (S.viewIdx > 0) ensureGrade(S.viewIdx - 1)
}

function reportEngineError(code) {
  if (code === 'conn' || code === 'bad_fen') return
  if (code === 'no_engine') { $('#analysisHint').textContent = T('noEngineHelp', { dir: SYS.enginesDir || 'engines' }); $('#analysisHint').hidden = false; setPill('off', T('noEngine')); return }
  const now = Date.now()
  if (now - lastErrToast > 8000) { lastErrToast = now; toast(errText(code)) }
}
function errText(code) {
  if (code === 'bad_fen') return T('badFen')
  if (code === 'no_engine') return T('noEngineHelp', { dir: SYS.enginesDir || 'engines' })
  return T('engineDown')
}

// stop the engine whenever the window is not visible — no hidden CPU use
document.addEventListener('visibilitychange', () => {
  if (document.hidden) { S.paused = true; stopLive() }
  else { S.paused = false; requestLive(0) }
})

/* ======================================================================
   MOVE GRADING (the icons)
   The grade is derived from the analysis the engine already did for the
   position on the board; only a missing before/after position is searched,
   briefly and in the background.
   ====================================================================== */
const evalInflight = new Map()
function bgEval(fen, o) {
  if (evalInflight.has(fen)) return evalInflight.get(fen)
  const job = engine.bg(fen, o)
  const p = job.promise.then(res => {
    if (res.status === 'done') putEval(fen, { depth: res.depth, lines: res.lines, complete: true })
    return res
  }).finally(() => evalInflight.delete(fen))
  evalInflight.set(fen, p)
  return p
}

function legalOf(m) {
  if (m.legal === undefined) m.legal = legalMovesOf(m.before)
  return m.legal
}

function computeGrade(idx) {
  const m = S.moves[idx]
  const evB = getEval(m.before), evA = evalAfter(m)
  const prev = idx > 0 ? S.moves[idx - 1] : null
  let prevLoss = null
  if (prev) {
    if (prev.grade) prevLoss = prev.grade.loss
    else { const L = R.moveLoss(prev, getEval(prev.before), evalAfter(prev)); prevLoss = L ? L.loss : null }
  }
  const book = isBookMove(m)
  const legalBefore = legalOf(m)
  const g = R.classifyMove(m, {
    isBook: book, legalBefore, evB, evA, prevLoss,
    isRecapture: !!(prev && prev.captured && m.captured && prev.to === m.to),
    sacrifice: !book && legalBefore > 1 && evB ? R.isSacrifice(m, evB) : false
  })
  if (!g) return null
  const best = evB && evB.lines[0] && evB.lines[0].pv && evB.lines[0].pv[0]
  if (best && best !== R.uciOf(m)) { const s = pvToSan(m.before, [best], 1)[0]; if (s) g.bestSan = s }
  return g
}

async function ensureGrade(idx, force = false) {
  const m = S.moves[idx]
  if (!m || m.grade || (!S.settings.liveIcons && !force) || (m.gradeTries || 0) >= 3) return
  const gid = S.gameId
  await ensureOpenBook()
  if (gid !== S.gameId || m.grade) return
  const P = profile()
  if (!isBookMove(m) && legalOf(m) !== 1) {
    const need = []
    if (!hasEval(m.before, P.gradeDepth)) need.push(m.before)
    if (!m.over && !hasEval(m.after, P.gradeDepth)) need.push(m.after)
    if (need.length) {
      if (m.gradeBusy) return
      m.gradeBusy = true
      m.gradeTries = (m.gradeTries || 0) + 1
      try {
        for (const fen of need) {
          await bgEval(fen, { depth: P.gradeDepth, multipv: 2, movetime: P.gradeMovetime, threads: P.threads, hash: P.hash, syzygy: S.settings.syzygy })
          if (gid !== S.gameId) return
        }
      } finally { m.gradeBusy = false }
    }
  }
  if (gid !== S.gameId || m.grade) return
  const g = computeGrade(idx)
  if (g) {
    m.grade = g
    updateMoveIcon(idx)
    if (idx === S.viewIdx - 1) { renderBadge(); renderReviewStrip() }
  }
}

/* ======================================================================
   INPUT — click-to-move and drag-and-drop (pointer events: mouse, touch, pen)
   ====================================================================== */
let drag = null, ghost = null
const sqEl = name => squares.find(e => e._name === name)
const targetsOf = from => new Set(viewGame.moves({ square: from, verbose: true }).map(m => m.to))

function squareFromPoint(x, y) {
  const r = boardEl.getBoundingClientRect(), cw = r.width / 8
  const c = Math.floor((x - r.left) / cw), rr = Math.floor((y - r.top) / cw)
  if (c < 0 || c > 7 || rr < 0 || rr > 7) return null
  return FILES[S.flipped ? 7 - c : c] + (S.flipped ? rr + 1 : 8 - rr)
}

boardEl.addEventListener('contextmenu', e => { if (ED.on) e.preventDefault() })

boardEl.addEventListener('pointerdown', e => {
  if (ED.on) {
    const sq = squareFromPoint(e.clientX, e.clientY)
    if (sq) { edClick(sq, e.button === 2); e.preventDefault() }
    return
  }
  if (e.pointerType === 'mouse' && e.button !== 0) return
  sounds.unlock()
  if (!canMoveNow() || !$('#promo').hidden) return
  const name = squareFromPoint(e.clientX, e.clientY)
  if (!name) return
  const piece = viewGame.get(name)
  const own = !!piece && piece.color === viewGame.turn()
  // a piece is already selected and this is one of its destinations: complete the move on release
  if (S.pendingFrom && S.pendingFrom !== name && targetsOf(S.pendingFrom).has(name)) {
    drag = { kind: 'tap', from: S.pendingFrom, to: name, id: e.pointerId }
    try { boardEl.setPointerCapture(e.pointerId) } catch (_) { }
    e.preventDefault()
    return
  }
  if (own) {
    drag = { kind: 'piece', from: name, wasSel: S.pendingFrom === name, x0: e.clientX, y0: e.clientY, active: false, id: e.pointerId, hover: null }
    try { boardEl.setPointerCapture(e.pointerId) } catch (_) { }
    if (!drag.wasSel) { S.pendingFrom = name; renderBoard() }
    e.preventDefault()
    return
  }
  if (S.pendingFrom) { S.pendingFrom = null; renderBoard() }
})

boardEl.addEventListener('pointermove', e => {
  if (!drag || drag.kind !== 'piece' || e.pointerId !== drag.id) return
  if (!drag.active) {
    if (Math.hypot(e.clientX - drag.x0, e.clientY - drag.y0) < 6) return
    startDrag()
  }
  drag.x = e.clientX; drag.y = e.clientY
  if (!drag.raf) drag.raf = requestAnimationFrame(updateGhost)
})

function startDrag() {
  const el = sqEl(drag.from)
  if (!el || !el._piece) { drag = null; return }
  drag.active = true
  drag.size = boardEl.clientWidth / 8
  drag.targets = targetsOf(drag.from)
  ghost = document.createElement('img')
  ghost.className = 'drag-ghost' + (/pstyle-(\w+)/.test(pieceClass()) ? ' pstyle-' + pieceClass().match(/pstyle-(\w+)/)[1] : '')
  ghost.src = pieceSrc(el._piece)
  ghost.draggable = false
  ghost.style.width = ghost.style.height = (drag.size * 0.96) + 'px'
  ghost.style.transform = `translate(${drag.x0 - drag.size * 0.48}px,${drag.y0 - drag.size * 0.48}px)`
  document.body.appendChild(ghost)
  el.classList.add('src')
  boardEl.classList.add('dragging')
}

function updateGhost() {
  if (!drag || !ghost) return
  drag.raf = 0
  ghost.style.transform = `translate(${drag.x - drag.size * 0.48}px,${drag.y - drag.size * 0.48}px)`
  const sq = squareFromPoint(drag.x, drag.y)
  const hov = sq && drag.targets.has(sq) ? sq : null
  if (hov !== drag.hover) {
    if (drag.hover) { const o = sqEl(drag.hover); if (o) o.classList.remove('hov') }
    drag.hover = hov
    if (hov) { const n = sqEl(hov); if (n) n.classList.add('hov') }
  }
}

function endDragVisuals(d) {
  if (ghost) { ghost.remove(); ghost = null }
  boardEl.classList.remove('dragging')
  for (const el of squares) { el.classList.remove('src'); el.classList.remove('hov') }
  if (d && d.raf) cancelAnimationFrame(d.raf)
}

function cancelDrag(clearSelection = true) {
  const d = drag
  drag = null
  endDragVisuals(d)
  if (d && clearSelection) { S.pendingFrom = null; renderBoard() }
}

boardEl.addEventListener('pointerup', e => {
  if (!drag || e.pointerId !== drag.id) return
  const d = drag
  drag = null
  try { boardEl.releasePointerCapture(e.pointerId) } catch (_) { }
  const to = squareFromPoint(e.clientX, e.clientY)
  if (d.kind === 'tap') { if (to === d.to) attemptMove(d.from, d.to); return }
  if (d.active) {
    endDragVisuals(d)
    if (to === d.from) return                        // put back on its own square: stay selected
    if (to && attemptMove(d.from, to, { dragged: true })) return
    if (to) sounds.play('illegal')
    S.pendingFrom = null; renderBoard()              // snap back
    return
  }
  if (d.wasSel) { S.pendingFrom = null; renderBoard() } // second click on the selected piece deselects it
})
boardEl.addEventListener('pointercancel', () => cancelDrag())

// Shared by click-to-move and drag-and-drop: true if `to` was a legal destination
// for the piece on `from` (and either moved it or opened the promotion picker).
function attemptMove(from, to, opts = {}) {
  const found = viewGame.moves({ square: from, verbose: true }).find(m => m.to === to)
  if (!found) return false
  if (found.promotion) { askPromotion(from, to, opts); return true }
  doMove(from, to, undefined, opts)
  return true
}

function askPromotion(from, to, opts) {
  const color = viewGame.turn()
  const box = $('#promo')
  box.innerHTML = ['q', 'r', 'b', 'n'].map(p => `<button data-p="${p}"><img src="${pieceSrc(color + p)}" alt="${p}"></button>`).join('')
  box.hidden = false
  box.onclick = e => {
    const b = e.target.closest('button')
    if (!b) return
    box.hidden = true
    doMove(from, to, b.dataset.p, opts)
  }
}

/* ======================================================================
   MOVES & GAME FLOW
   ====================================================================== */
function doMove(from, to, promotion, opts = {}) {
  if (S.viewIdx < S.moves.length) S.moves = S.moves.slice(0, S.viewIdx) // played from a past position: drop the future
  const before = viewGame.fen()
  let mv
  try { mv = viewGame.move({ from, to, promotion: promotion || 'q' }) } catch (e) { return false }
  if (!mv) return false
  finishMove(mv, before, opts)
  return true
}
// used by the Explorer tab: a move given as SAN text (e.g. "Nf3")
function doMoveSAN(san) {
  if (S.viewIdx < S.moves.length) S.moves = S.moves.slice(0, S.viewIdx)
  const before = viewGame.fen()
  let mv
  try { mv = viewGame.move(san) } catch (e) { return false }
  if (!mv) return false
  finishMove(mv, before)
  return true
}

function finishMove(mv, before, opts = {}) {
  const rec = moveRecord(mv, before, viewGame)
  S.moves.push(rec)
  S.viewIdx = S.moves.length
  S.pendingFrom = null
  hideReport()
  renderBoard(opts.dragged ? null : { from: mv.from, to: mv.to })
  renderMoves()
  sounds.play(soundFor(rec, !!rec.over))
  const st = gameStatus(viewGame)
  if (st) { toast(st); $('#analysisHint').textContent = st }
  if (S.playing && !rec.over) { maybeBotMove(); return }
  if (S.playing && rec.over) { S.playing = false; $('#playHint').textContent = st }
  requestLive(0)
}

function gameStatus(g) {
  if (g.isCheckmate()) return T('checkmate')
  if (g.isStalemate()) return T('stalemate')
  if (g.isDraw()) return T('draw')
  return null
}

// move the board view to ply `i` without replaying the whole game when possible
function gotoIdx(i, { sound = false } = {}) {
  i = clamp(i, 0, S.moves.length)
  if (i === S.viewIdx) return
  const step = i === S.viewIdx + 1
  const m = step ? S.moves[i - 1] : null
  S.viewIdx = i
  if (step) viewGame.move({ from: m.from, to: m.to, promotion: m.promotion || undefined })
  else rebuildView()
  S.pendingFrom = null
  renderBoard(step && sound ? { from: m.from, to: m.to } : null)
  renderMoves()
  if (step && sound) sounds.play(soundFor(m, !!m.over))
  requestLive(150)
}

function resetGame(rootFen) {
  if (ED.on) { ED.on = false; ED.pick = '' }
  S.gameId++
  engine.cancelAll()
  stopLive()
  abortBot()
  cancelDrag(false)
  S.rootFen = rootFen || START
  S.moves = []; S.viewIdx = 0; S.pendingFrom = null
  S.playing = false; S.thinking = false; S.analysingAll = false; S.reviewCancel = false
  hideProgress(); hideReport()
  $('#promo').hidden = true
  rebuildView()
}

/* ---------------- controls ---------------- */
$('#btnNew').onclick = () => {
  resetGame(START)
  renderBoard(); renderMoves(); clearEvalPanel()
  $('#playHint').textContent = ''
  $('#analysisHint').textContent = T('analysisHint')
  sounds.play('game-start')
  requestLive(0)
}
$('#btnFlip').onclick = () => { S.flipped = !S.flipped; renderBoard() }
$('#btnUndo').onclick = () => {
  if (S.viewIdx === 0 || S.analysingAll) return
  abortBot()
  if (S.viewIdx < S.moves.length) S.moves = S.moves.slice(0, S.viewIdx)
  S.moves.pop(); S.viewIdx = S.moves.length
  rebuildView()
  // against the bot, take back the bot's reply as well so it is the player's turn again
  if (S.playing && S.moves.length && viewGame.turn() !== S.playerColor) { S.moves.pop(); S.viewIdx = S.moves.length; rebuildView() }
  S.pendingFrom = null
  hideReport()
  renderBoard(); renderMoves(); requestLive(0)
  if (S.playing && viewGame.turn() !== S.playerColor) maybeBotMove()
}
$('#btnPrev').onclick = () => { if (!S.thinking && !S.analysingAll) gotoIdx(S.viewIdx - 1) }
$('#btnNext').onclick = () => { if (!S.thinking && !S.analysingAll) gotoIdx(S.viewIdx + 1, { sound: true }) }
$('#btnCopyFen').onclick = async () => {
  if (await copyText(fenOfView())) toast(T('copied')); else await askText('FEN', fenOfView())
}
$('#btnLoadFen').onclick = async () => {
  const f = await askText(T('pasteFen'), fenOfView())
  if (!f || !f.trim()) return
  try {
    const g = new Chess(f.trim())
    resetGame(g.fen())
    renderBoard(); renderMoves(); clearEvalPanel(); requestLive(0)
  } catch (e) { toast(T('badFen')) }
}
$('#pgnFile').onchange = e => {
  const file = e.target.files[0]; if (!file) return
  const rd = new FileReader()
  rd.onload = () => loadPgnText(rd.result)
  rd.readAsText(file)
  e.target.value = ''
}
function loadPgnText(txt, opts = {}) {
  try {
    if (!opts.live) LV.viewed = ''
    const g = new Chess()
    CC.lastPgn = txt
    g.loadPgn(txt)
    const hist = g.history({ verbose: true })
    resetGame(START)
    const replay = new Chess(START)
    for (const h of hist) {
      const before = replay.fen()
      const m = replay.move({ from: h.from, to: h.to, promotion: h.promotion })
      S.moves.push(moveRecord(m, before, replay))
    }
    S.viewIdx = S.moves.length
    rebuildView(); renderBoard(); renderMoves(); clearEvalPanel(); requestLive(0)
    if (!opts.quiet) toast(T('pgnLoaded'))
  } catch (e) { toast('PGN: ' + e.message) }
}
$('#btnSavePgn').onclick = () => {
  const g = new Chess(S.rootFen)
  for (const m of S.moves) { try { g.move({ from: m.from, to: m.to, promotion: m.promotion }) } catch (e) { } }
  const blob = new Blob([g.pgn()], { type: 'application/x-chess-pgn' })
  const a = document.createElement('a')
  a.href = URL.createObjectURL(blob)
  a.download = 'cfp-game.pgn'
  a.click()
  setTimeout(() => URL.revokeObjectURL(a.href), 2000)
  toast(T('pgnSaved'))
}
$('#moves').addEventListener('click', e => {
  const el = e.target.closest('.mv')
  if (!el || S.thinking || S.analysingAll) return
  gotoIdx(parseInt(el.dataset.i, 10) + 1)
})

document.addEventListener('keydown', e => {
  const tag = (e.target && e.target.tagName) || ''
  if (e.key === 'Escape') { if (drag) cancelDrag(); else if (S.pendingFrom) { S.pendingFrom = null; renderBoard() }; return }
  if (/INPUT|TEXTAREA|SELECT/.test(tag) || e.ctrlKey || e.metaKey || e.altKey) return
  if (e.key === 'ArrowLeft') $('#btnPrev').click()
  else if (e.key === 'ArrowRight') $('#btnNext').click()
  else if (e.key === 'Home') gotoIdx(0)
  else if (e.key === 'End') gotoIdx(S.moves.length)
  else if (e.key === 'f') $('#btnFlip').click()
  else if (e.key === 'u') $('#btnUndo').click()
})
window.addEventListener('pointerdown', () => sounds.unlock(), { once: true })

/* ======================================================================
   PLAY vs BOT
   ====================================================================== */
let botAbort = null
function abortBot() {
  if (botAbort) { botAbort.abort(); botAbort = null } // aborting the request stops the engine at once
  S.thinking = false
}

function renderBots() {
  const el = $('#bots')
  el.innerHTML = BOTS.map(b => `
    <div class="bot ${S.bot && S.bot.id === b.id ? 'sel' : ''}" data-id="${esc(b.id)}">
      <img src="${b.file}" alt="${esc(b.name)}" loading="lazy" draggable="false">
      <div class="nm">${esc(b.name)} ${b.country ? COUNTRY[b.country] || '' : ''}</div>
      <div class="lv">LV ${b.level} · ${b.style === 'agg' ? '⚔' : b.style === 'def' ? '🛡' : '♟'} · ${b.elo}</div>
    </div>`).join('')
  el.onclick = e => {
    const it = e.target.closest('.bot')
    if (!it) return
    el.querySelectorAll('.bot').forEach(x => x.classList.remove('sel'))
    it.classList.add('sel')
    S.bot = BOTS.find(b => b.id === it.dataset.id)
    $('#playHint').textContent = `${S.bot.name} · Elo ~${S.bot.elo}`
  }
}
async function loadBots() {
  try {
    const d = await getJSON('/api/bots')
    BOTS = (d.files || []).map(f => parseBot(f, d.meta))
  } catch (e) { BOTS = [] }
  renderBots()
}

$('#btnStartPlay').onclick = () => {
  if (!S.bot) { toast(T('selectBot')); return }
  const bot = S.bot, color = $('#playSide').value
  resetGame(START)
  S.bot = bot
  S.playerColor = color
  S.flipped = color === 'b'
  S.playing = true
  renderBoard(); renderMoves(); clearEvalPanel()
  $('#playHint').textContent = T('yourTurn')
  sounds.play('game-start')
  if (color === 'b') maybeBotMove(); else requestLive(0)
}
$('#btnResign').onclick = () => {
  abortBot()
  S.playing = false
  renderBoard()
  toast(T('resignMsg'))
  $('#playHint').textContent = T('resignMsg')
  sounds.play('game-end')
}

async function maybeBotMove() {
  if (!S.playing || S.thinking) return
  const g = viewGame
  if (g.isGameOver()) { S.playing = false; return }
  if (g.turn() === S.playerColor) { $('#playHint').textContent = T('yourTurn'); requestLive(0); return }
  const gid = S.gameId
  S.thinking = true
  stopLive()
  renderBoard()
  $('#playHint').textContent = T('thinking')
  // the player's last move gets its icon first (a very short search), then the bot answers
  if (S.moves.length) { try { await ensureGrade(S.moves.length - 1) } catch (e) { } }
  if (gid !== S.gameId || !S.thinking) return
  const P = profile()
  const reqFen = g.fen()
  botAbort = new AbortController()
  const ctl = botAbort
  const movetime = 300 + S.bot.level * 160
  try {
    const r = await fetch(`/api/move?fen=${encodeURIComponent(reqFen)}&elo=${S.bot.elo}&movetime=${movetime}&threads=${Math.min(P.threads, 4)}`, { signal: ctl.signal })
    const d = await r.json()
    if (gid !== S.gameId || ctl.signal.aborted) return
    if (d.error) { toast(errText(d.error)); S.thinking = false; renderBoard(); return }
    if (d.bestmove && d.bestmove !== '(none)' && fenOfView() === reqFen) {
      const from = d.bestmove.slice(0, 2), to = d.bestmove.slice(2, 4), promo = d.bestmove.length > 4 ? d.bestmove[4] : undefined
      const before = viewGame.fen()
      const mv = viewGame.move({ from, to, promotion: promo })
      if (mv) {
        const rec = moveRecord(mv, before, viewGame)
        S.moves.push(rec)
        S.viewIdx = S.moves.length
        hideReport()
        renderBoard({ from: mv.from, to: mv.to }); renderMoves()
        sounds.play(soundFor(rec, !!rec.over))
      }
    }
  } catch (e) {
    if (e.name === 'AbortError') return
    toast('engine: ' + e.message)
  }
  if (botAbort === ctl) botAbort = null
  S.thinking = false
  const st = gameStatus(viewGame)
  if (st) { S.playing = false; toast(st); $('#playHint').textContent = st; renderBoard(); requestLive(0); return }
  $('#playHint').textContent = T('yourTurn')
  renderBoard()
  requestLive(0)
}

/* ======================================================================
   GAME REVIEW — quick or deep, with a cancel button, accuracy per side,
   a count of every move type and an evaluation graph
   ====================================================================== */
const sleep = ms => new Promise(r => setTimeout(r, ms))
function hideProgress() { $('#allProgress').hidden = true }
function hideReport() { S.report = null; $('#reviewCard').hidden = true }

function setProgress(done, total) {
  $('#allBar').style.width = (total ? done / total * 100 : 0).toFixed(1) + '%'
  $('#allTxt').textContent = T('reviewing', { done, total })
}

async function runReview(kind) {
  if (!S.moves.length) { toast(T('analysisHint')); return }
  if (S.analysingAll) return
  await ensureOpenBook()
  const gid = S.gameId
  S.analysingAll = true; S.reviewCancel = false
  stopLive(); engine.cancelAll()
  renderBoard()
  const K = modeParams(kind === 'deep' ? 'deep' : 'quick')
  const Rv = K.review
  const syzygy = S.settings.syzygy
  const fens = [S.rootFen, ...S.moves.map(m => m.after)]
  const isTerminal = i => i > 0 && !!S.moves[i - 1].over
  const needs = (f, depth, movetime) => !satisfied(getEval(f), depth, { movetime })
  const tasks = fens.map((f, i) => ({ f, i })).filter(t => !isTerminal(t.i) && needs(t.f, Rv.depth, Rv.movetime))
  let done = 0, total = tasks.length, errors = 0
  $('#allProgress').hidden = false
  setProgress(0, total)

  const search = async (fen, depth, movetime) => {
    const job = engine.bg(fen, { depth, multipv: Rv.multipv, movetime, threads: K.threads, hash: K.hash, syzygy })
    const res = await job.promise
    if (res.status === 'done') {
      putEval(fen, { depth: res.depth, lines: res.lines, complete: true })
      const e = getEval(fen)
      if (e && res.depth < depth) e.capMs = movetime
    } else if (res.status === 'error') errors++
    return res
  }
  const aborted = () => S.reviewCancel || gid !== S.gameId || errors >= 3

  for (const t of tasks) {
    if (aborted()) break
    await search(t.f, Rv.depth, Rv.movetime)
    setProgress(++done, total)
  }

  const gradeAll = () => {
    for (const m of S.moves) { m.grade = null; m.gradeTries = 0 }
    for (let i = 0; i < S.moves.length; i++) { const g = computeGrade(i); if (g) S.moves[i].grade = g }
  }

  if (!aborted()) {
    gradeAll()
    // deep review: look again, deeper, at the moves that decided the game
    if (Rv.verify) {
      const flagged = []
      S.moves.forEach((m, i) => { if (m.grade && ['blunder', 'mistake', 'miss', 'missedwin', 'brilliant', 'great'].includes(m.grade.key)) flagged.push(i) })
      const extra = []
      for (const i of flagged.slice(0, 12)) {
        extra.push(S.moves[i].before)
        if (!S.moves[i].over) extra.push(S.moves[i].after)
      }
      const uniq = [...new Set(extra)]
      total += uniq.length
      setProgress(done, total)
      for (const f of uniq) {
        if (aborted()) break
        await search(f, Rv.depth + 2, Math.round(Rv.movetime * 1.5))
        setProgress(++done, total)
      }
      if (!aborted()) gradeAll()
    }
  }

  if (gid !== S.gameId) return // a new game replaced this one
  S.analysingAll = false
  hideProgress()
  const cancelled = S.reviewCancel || errors >= 3
  S.reviewCancel = false
  renderMoves(); renderBoard()
  if (cancelled) { toast(errors >= 3 ? T('engineDown') : T('reviewCancelled')) }
  else { S.report = { kind }; renderReport(kind); renderFullReport(); switchTab('analysis'); toast(T('reviewDone')); ccAutoArchive(kind) }
  requestLive(0)
}
$('#btnReviewQuick').onclick = () => runReview('quick')
$('#btnReviewDeep').onclick = () => runReview('deep')
$('#btnReviewCancel').onclick = () => { S.reviewCancel = true; engine.cancelAll() }

function renderReport(kind) {
  const sum = R.summarize(S.moves)
  const fmt = a => (a === null ? '—' : a.toFixed(1) + '%')
  $('#accW').textContent = fmt(sum.w.acc)
  $('#accB').textContent = fmt(sum.b.acc)
  $('#rcMode').textContent = kind === 'deep' ? T('modeDeepS') : T('modeQuickS')
  const rows = R.GRADE_ORDER.filter(k => (sum.w.counts[k] || 0) + (sum.b.counts[k] || 0) > 0)
  $('#rcTable').innerHTML = rows.map(k =>
    `${gradeIcon(k, 'ic')}<span>${esc(T('g_' + k))}</span><span class="n">${sum.w.counts[k] || 0}</span><span class="n">${sum.b.counts[k] || 0}</span>`).join('')
  renderGraph()
  $('#reviewCard').hidden = false
}

// white's winning chances after every move; the shaded part is white's share
function renderGraph() {
  const svg = $('#rcGraph')
  const fens = [S.rootFen, ...S.moves.map(m => m.after)]
  const series = fens.map((f, i) => {
    if (i > 0) { const m = S.moves[i - 1]; if (m.over === 'mate') return m.color === 'w' ? 100 : 0; if (m.over === 'draw') return 50 }
    const e = getEval(f)
    return e ? R.evalWin(e, 'w') : null
  })
  let last = 50
  const vals = series.map(v => (v === null || v === undefined ? last : (last = v)))
  const n = Math.max(1, vals.length - 1)
  const pts = vals.map((v, i) => `${(i / n * 300).toFixed(1)},${(70 - v / 100 * 70).toFixed(1)}`)
  svg.innerHTML =
    `<polygon points="0,70 ${pts.join(' ')} 300,70" fill="rgba(240,244,250,.88)"/>` +
    `<polyline points="${pts.join(' ')}" fill="none" stroke="#5aa9ff" stroke-width="1.4" vector-effect="non-scaling-stroke"/>` +
    `<line x1="0" y1="35" x2="300" y2="35" stroke="rgba(0,0,0,.35)" stroke-width="1" stroke-dasharray="3 3" vector-effect="non-scaling-stroke"/>` +
    `<line id="rcCur" x1="0" y1="0" x2="0" y2="70" stroke="#ffb648" stroke-width="1.6" vector-effect="non-scaling-stroke"/>`
  svg._n = n
  updateGraphMarker()
}
function updateGraphMarker() {
  const svg = $('#rcGraph'), cur = svg && svg.querySelector('#rcCur')
  if (!cur || !svg._n) return
  const x = S.viewIdx / svg._n * 300
  cur.setAttribute('x1', x); cur.setAttribute('x2', x)
}
$('#rcGraph').addEventListener('click', e => {
  const svg = $('#rcGraph')
  if (!svg._n || S.thinking || S.analysingAll) return
  const r = svg.getBoundingClientRect()
  gotoIdx(Math.round((e.clientX - r.left) / r.width * svg._n))
})

/* ======================================================================
   OPENINGS, TRAPS, EXPLORER and the opening book (trie of known lines)
   ====================================================================== */
let openSide = 'all', trapSide = 'all', openingsTimer = null, trapTimer = null
$('#openSearch').oninput = e => {
  clearTimeout(openingsTimer)
  openingsTimer = setTimeout(() => loadOpenings(e.target.value), 220)
}
$('#openSideFilter').onclick = e => {
  const b = e.target.closest('.sf'); if (!b) return
  openSide = b.dataset.side
  $('#openSideFilter').querySelectorAll('.sf').forEach(x => x.classList.toggle('active', x === b))
  loadOpenings($('#openSearch').value)
}
async function loadOpenings(q) {
  const p = new URLSearchParams({ limit: 80, q: q || '' })
  if (openSide !== 'all') p.set('side', openSide)
  const d = await getJSON('/api/openings?' + p.toString())
  $('#openCount').textContent = d.items.length
  $('#openList').innerHTML = d.items.map(o => {
    const ww = o.whiteWin, bw = o.blackWin
    const bar = (ww != null && bw != null) ? `<div class="wbar"><div class="wfill" style="width:${Math.round(ww)}%"></div></div>` : ''
    return `<div class="item op-item" data-moves="${esc(o.moves)}">
      <div class="op-top"><span class="t">${esc(o.name)}</span>${o.tag ? `<span class="op-tag">${esc(o.tag)}</span>` : ''}</div>
      <div class="m">${esc(o.moves)}</div>
      ${bar}
      <div class="meta">${o.count ? `<bdi>${o.count}</bdi> · ` : ''}${ww != null ? `${esc(T('white'))} <bdi>${ww.toFixed(0)}%</bdi> · ${esc(T('black'))} <bdi>${bw.toFixed(0)}%</bdi>` : ''}</div>
    </div>`
  }).join('') || '<div class="hint">—</div>'
}
$('#openList').onclick = e => { const it = e.target.closest('.item'); if (it) loadMovesLine(it.dataset.moves) }

$('#trapSearch').oninput = e => {
  clearTimeout(trapTimer)
  trapTimer = setTimeout(() => loadTraps(e.target.value), 220)
}
$('#trapSideFilter').onclick = e => {
  const b = e.target.closest('.sf'); if (!b) return
  trapSide = b.dataset.side
  $('#trapSideFilter').querySelectorAll('.sf').forEach(x => x.classList.toggle('active', x === b))
  loadTraps($('#trapSearch').value)
}
async function loadTraps(q) {
  const p = new URLSearchParams({ limit: 60, q: q || '' })
  if (trapSide !== 'all') p.set('side', trapSide)
  const d = await getJSON('/api/traps?' + p.toString())
  $('#trapList').innerHTML = d.items.map(t => `
    <div class="item op-item" data-moves="${esc(t.moves)}">
      <div class="op-top"><span class="t">${esc(t.name)}${t.variant ? ' — ' + esc(t.variant) : ''}</span></div>
      <div class="m">${esc(t.moves)}</div>
      <div class="meta">${esc(t.side)} · ${esc(t.source || '')}</div>
    </div>`).join('') || '<div class="hint">—</div>'
}
$('#trapList').onclick = e => { const it = e.target.closest('.item'); if (it) loadMovesLine(it.dataset.moves) }

// Percentages reflect weight within the bundled set of named lines — not live statistics.
const openBook = { count: 0, children: {} }
let openBookPromise = null
function ensureOpenBook() {
  if (openBookPromise) return openBookPromise
  openBookPromise = getJSON('/api/openings?all=1').then(d => {
    for (const o of d.items) {
      const toks = o.moves.trim().split(/\s+/).filter(Boolean)
      const w = Math.max(1, o.count || 1)
      let node = openBook
      node.count += w
      for (const tok of toks) {
        if (!node.children[tok]) node.children[tok] = { count: 0, children: {}, name: o.name }
        node = node.children[tok]
        node.count += w
      }
    }
  }).catch(() => { openBookPromise = null })
  return openBookPromise
}
function bookNodeForMoves(sanList) {
  let node = openBook
  for (const san of sanList) { node = node.children[san]; if (!node) return null }
  return node
}
function isBookMove(mv) {
  const idx = S.moves.indexOf(mv)
  if (idx < 0) return false
  return !!bookNodeForMoves(S.moves.slice(0, idx + 1).map(m => m.san))
}

function renderExplorerIfActive() { if ($('#pane-explorer').classList.contains('active')) renderExplorer() }
async function renderExplorer() {
  await ensureOpenBook()
  const sanSoFar = S.moves.slice(0, S.viewIdx).map(m => m.san)
  $('#explorerLine').textContent = sanSoFar.join(' ') || T('explorerStart')
  const node = bookNodeForMoves(sanSoFar)
  const list = $('#explorerList')
  if (!node || !Object.keys(node.children).length) { list.innerHTML = `<div class="hint">${esc(T('explorerNoData'))}</div>`; return }
  const total = node.count || 1
  const rows = Object.entries(node.children)
    .map(([san, child]) => ({ san, pct: (child.count / total) * 100, name: child.name }))
    .sort((a, b) => b.pct - a.pct)
  list.innerHTML = rows.map(r => `
    <div class="item explorer-item" data-san="${esc(r.san)}">
      <div class="t">${esc(r.san)}</div>
      <div class="m">${esc(r.name || '')}</div>
      <div class="pctbar"><div class="pctfill" style="width:${r.pct.toFixed(1)}%"></div></div>
      <div class="meta">${r.pct.toFixed(1)}%</div>
    </div>`).join('')
}
$('#explorerList').onclick = e => {
  const it = e.target.closest('.explorer-item'); if (!it || S.thinking || S.analysingAll) return
  if (S.playing && viewGame.turn() !== S.playerColor) return
  doMoveSAN(it.dataset.san)
}

function loadMovesLine(movesStr) {
  const toks = movesStr.trim().split(/\s+/)
  resetGame(START)
  const g = new Chess(START)
  for (const t of toks) {
    try {
      const mv = g.move(t)
      if (!mv) break
      S.moves.push(moveRecord(mv, mv.before, g))
    } catch (e) { break }
  }
  S.viewIdx = S.moves.length
  rebuildView(); renderBoard(); renderMoves(); clearEvalPanel(); requestLive(0)
  switchTab('analysis')
}

/* ---------------- tabs ---------------- */
function switchTab(name) {
  const wasEditor = ED.on
  if (name === 'editor' && !ED.on) edEnter()
  else if (ED.on && name !== 'editor') { ED.on = false; ED.pick = '' }
  document.querySelectorAll('.tab').forEach(t => t.classList.toggle('active', t.dataset.tab === name))
  document.querySelectorAll('.pane').forEach(p => p.classList.toggle('active', p.id === 'pane-' + name))
  if (wasEditor && name !== 'editor') renderBoard()
  if (name === 'live') lvOnShow()
}
document.querySelector('.tabs').onclick = e => {
  const t = e.target.closest('.tab'); if (!t) return
  switchTab(t.dataset.tab)
  if (t.dataset.tab === 'openings' && !$('#openList').children.length) loadOpenings('')
  if (t.dataset.tab === 'traps' && !$('#trapList').children.length) loadTraps('')
  if (t.dataset.tab === 'explorer') renderExplorer()
}

/* ======================================================================
   SETTINGS, performance mode and the device test
   ====================================================================== */
function saveSettings() { try { localStorage.setItem('chessis-settings', JSON.stringify(S.settings)) } catch (e) { } }

function previewModeFields(mode) {
  const m = mode === 'auto' ? effectiveModeForAuto() : mode
  if (m === 'custom') return
  const p = modeParams(m)
  $('#setDepth').value = p.depth; $('#setMpv').value = p.show; $('#setThreads').value = p.threads; $('#setHash').value = p.hash
}
function effectiveModeForAuto() { return S.device ? ({ low: 'quick', mid: 'balanced', high: 'balanced' }[S.device.tier] || 'balanced') : 'balanced' }

function syncSettingsUI() {
  const st = S.settings, P = profile()
  $('#setMode').value = st.mode
  const custom = st.mode === 'custom'
  $('#setDepth').value = custom ? st.depth : P.depth
  $('#setMpv').value = custom ? st.multipv : P.show
  $('#setThreads').value = custom ? (st.threads || P.threads) : P.threads
  $('#setHash').value = custom ? (st.hash || P.hash) : P.hash
  $('#setThreads').max = Math.max(1, SYS.cpus)
  $('#setHash').max = Math.max(16, SYS.maxHash)
  $('#setSyzygy').value = st.syzygy || ''
  $('#setBoard').value = st.boardTheme || 'sage'
  $('#setPieces').value = st.pieceStyle || 'classic'
  $('#setSound').checked = !!st.sound
  $('#setVolume').value = st.volume
  $('#setIcons').checked = !!st.liveIcons
  toggleCustomUploadRows()
}
for (const id of ['#setDepth', '#setMpv', '#setThreads', '#setHash']) $(id).addEventListener('input', () => { $('#setMode').value = 'custom' })
$('#setMode').onchange = e => previewModeFields(e.target.value)

function loadSettings() {
  try {
    const s = JSON.parse(localStorage.getItem('chessis-settings') || 'null')
    if (s) Object.assign(S.settings, s)
  } catch (e) { }
  if (!['auto', 'quick', 'balanced', 'deep', 'custom'].includes(S.settings.mode)) S.settings.mode = 'auto'
  loadCustomAssets()
  applySettingsEffects()
  syncSettingsUI()
}
function applySettingsEffects() {
  applyBoardTheme()
  applyPieceStyle()
  sounds.configure(S.settings.sound, S.settings.volume / 100)
  renderResLine()
}

$('#btnApply').onclick = () => {
  const st = S.settings
  st.mode = $('#setMode').value
  if (st.mode === 'custom') {
    st.depth = clamp(parseInt($('#setDepth').value, 10) || 20, 6, 60)
    st.multipv = clamp(parseInt($('#setMpv').value, 10) || 2, 1, 6)
    st.threads = clamp(parseInt($('#setThreads').value, 10) || 0, 0, 64)
    st.hash = clamp(parseInt($('#setHash').value, 10) || 0, 0, 16384)
  }
  st.syzygy = $('#setSyzygy').value.trim()
  st.boardTheme = $('#setBoard').value
  st.pieceStyle = $('#setPieces').value
  st.sound = $('#setSound').checked
  st.volume = parseInt($('#setVolume').value, 10)
  st.liveIcons = $('#setIcons').checked
  saveSettings()
  applySettingsEffects()
  syncSettingsUI()
  renderBoard(); renderMoves()
  $('#setHint').textContent = T('done')
  stopLive(); requestLive(0)
  if (st.liveIcons && S.viewIdx > 0) ensureGrade(S.viewIdx - 1)
}

// quick mode buttons above the analysis lines
$('#modeBar').onclick = e => {
  const b = e.target.closest('button'); if (!b) return
  S.settings.mode = b.dataset.mode
  saveSettings(); syncSettingsUI(); renderResLine()
  stopLive(); requestLive(0)
}

// sound controls apply at once
$('#setSound').onchange = () => { S.settings.sound = $('#setSound').checked; sounds.configure(S.settings.sound, S.settings.volume / 100); saveSettings() }
$('#setVolume').oninput = () => { S.settings.volume = parseInt($('#setVolume').value, 10); sounds.configure(S.settings.sound, S.settings.volume / 100) }
$('#setVolume').onchange = () => { saveSettings(); sounds.play('move') }
$('#setIcons').onchange = () => {
  S.settings.liveIcons = $('#setIcons').checked
  saveSettings(); renderMoves(); renderBadge()
  if (S.settings.liveIcons && S.viewIdx > 0) ensureGrade(S.viewIdx - 1)
}

/* ---- device speed test ---- */
function showDeviceInfo() {
  const d = S.device
  if (!d) { $('#deviceInfo').textContent = ''; return }
  const ram = d.ramMB ? (d.ramMB / 1024).toFixed(1) + ' GB' : '?'
  const tier = { low: T('tierLow'), mid: T('tierMid'), high: T('tierHigh') }[d.tier] || d.tier
  const rec = { low: 'modeQuick', mid: 'modeBalanced', high: 'modeBalanced' }[d.tier] || 'modeBalanced'
  $('#deviceInfo').textContent = T('deviceDone', { cpus: d.cpus, ram, mnps: (d.nps / 1e6).toFixed(1), tier }) + ' — ' + T('recommend', { mode: T(rec) })
}
function loadDevice() {
  try {
    const d = JSON.parse(localStorage.getItem('cfp-device') || 'null')
    // a result saved on a different machine (other core count / memory) is not reused
    if (d && d.tier && d.cpus === SYS.cpus && Math.abs((d.ramMB || 0) - (SYS.ramMB || 0)) < 512) S.device = d
  } catch (e) { }
}
async function testDevice() {
  const info = $('#deviceInfo')
  info.textContent = T('testing')
  const before = $('#engineName').textContent
  setPill('load', T('testing'))
  stopLive(); engine.cancelAll()
  let d
  try { d = await runBench(1500) } catch (e) { d = { ok: false, error: 'conn' } }
  setPill('ok', SYS.engineName || before)
  if (!d.ok) { info.textContent = errText(d.error); requestLive(0); return null }
  S.device = { tier: d.tier, nps: d.nps, cpus: d.cpus, ramMB: d.ramMB, ts: Date.now() }
  try { localStorage.setItem('cfp-device', JSON.stringify(S.device)) } catch (e) { }
  showDeviceInfo(); renderResLine(); syncSettingsUI()
  requestLive(0)
  return S.device
}
$('#btnTestDevice').onclick = testDevice

/* ---- engine selection ---- */
async function loadEngineList() {
  try {
    const d = await getJSON('/api/engines')
    const sel = $('#setEngineList')
    sel.innerHTML = d.engines.map(e => `<option value="${esc(e.path)}" ${e.path === d.current ? 'selected' : ''}>${esc(e.name)}</option>`).join('')
    if (!d.engines.length) sel.innerHTML = `<option value="">—</option>`
  } catch (e) { }
}
async function loadEngineByPath(path) {
  $('#setHint').textContent = T('wait')
  stopLive(); engine.cancelAll()
  try {
    const d = await getJSON('/api/engine/reload?path=' + encodeURIComponent(path))
    if (d.ok) {
      SYS.engineName = d.name
      setPill('ok', d.name)
      EV.clear() // numbers from another engine are not comparable
      $('#setHint').textContent = d.name + ' — ' + T('done')
      loadEngineList()
    } else {
      $('#setHint').textContent = d.error ? errText(d.error) : 'error'
    }
  } catch (e) { $('#setHint').textContent = 'error' }
  requestLive(0)
}
$('#btnLoadEngine').onclick = () => { const p = $('#setEngine').value.trim(); if (p) loadEngineByPath(p) }
$('#setEngineList').onchange = e => { if (e.target.value) loadEngineByPath(e.target.value) }

/* ---- custom board / piece uploads ---- */
function toggleCustomUploadRows() {
  $('#rowBoardUpload').hidden = $('#setBoard').value !== 'custom'
  $('#rowPiecesUpload').hidden = $('#setPieces').value !== 'custom'
}
$('#setBoard').onchange = toggleCustomUploadRows
$('#setPieces').onchange = toggleCustomUploadRows

function readAsDataURL(file) {
  return new Promise((resolve, reject) => {
    const r = new FileReader()
    r.onload = () => resolve(r.result)
    r.onerror = reject
    r.readAsDataURL(file)
  })
}
$('#boardImgUpload').onchange = async e => {
  const file = e.target.files[0]
  if (!file) return
  customBoardImg = await readAsDataURL(file)
  try { localStorage.setItem('cfp-custom-board', customBoardImg) } catch (err) { toast('storage full') }
  applyBoardTheme()
  $('#setHint').textContent = T('customSaved')
}
// pieces are matched by file name: wp.svg / wn.png / bk.jpg … (case-insensitive)
$('#pieceFilesUpload').onchange = async e => {
  let matched = 0
  for (const f of [...e.target.files]) {
    const base = f.name.replace(/\.[^.]+$/, '').toLowerCase()
    if (PIECE_CODES.includes(base)) { customPieces[base] = await readAsDataURL(f); matched++ }
  }
  try { localStorage.setItem('cfp-custom-pieces', JSON.stringify(customPieces)) } catch (err) { toast('storage full') }
  $('#setHint').textContent = matched ? `${T('customSaved')} (${matched}/12)` : T('customSaved')
  applyPieceStyle(); renderBoard()
}
$('#btnResetCustom').onclick = () => {
  customPieces = {}; customBoardImg = ''
  localStorage.removeItem('cfp-custom-pieces'); localStorage.removeItem('cfp-custom-board')
  if ($('#setBoard').value === 'custom') $('#setBoard').value = 'sage'
  if ($('#setPieces').value === 'custom') $('#setPieces').value = 'classic'
  S.settings.boardTheme = $('#setBoard').value
  S.settings.pieceStyle = $('#setPieces').value
  saveSettings(); toggleCustomUploadRows(); applyBoardTheme(); applyPieceStyle(); renderBoard()
  $('#setHint').textContent = T('done')
}

/* ======================================================================
   LANGUAGE, TOAST, ENGINE STATUS, BOOT
   ====================================================================== */
function applyLang(lang) {
  LANG = ['ar', 'en', 'zh'].includes(lang) ? lang : 'en'
  document.documentElement.lang = LANG
  document.documentElement.dir = LANG === 'ar' ? 'rtl' : 'ltr'
  document.querySelectorAll('[data-i18n]').forEach(el => { el.textContent = T(el.dataset.i18n) })
  document.querySelectorAll('[data-i18n-ph]').forEach(el => { el.placeholder = T(el.dataset.i18nPh) })
  try { localStorage.setItem('chessis-lang', LANG) } catch (e) { }
  try {
    renderBoard(); renderLines(); renderMoves(); renderResLine(); showDeviceInfo(); renderBots()
    if (S.report) renderReport(S.report.kind)
  } catch (e) { /* first call happens before everything exists */ }
}
$('#langSel').onchange = e => applyLang(e.target.value)

let toastTimer = null
function toast(msg) {
  const el = $('#toast')
  el.textContent = msg
  el.hidden = false
  clearTimeout(toastTimer)
  toastTimer = setTimeout(() => { el.hidden = true }, 2600)
}

// In-app text dialog (replaces the browser's prompt(), which looks like a web page)
function askText(title, value = '') {
  return new Promise(resolve => {
    const back = document.createElement('div'); back.className = 'dlg-back'
    const box = document.createElement('div'); box.className = 'dlg'
    const h = document.createElement('div'); h.className = 'dlg-t'; h.textContent = title
    const inp = document.createElement('input'); inp.className = 'input'; inp.value = value
    inp.spellcheck = false; inp.autocomplete = 'off'; inp.dir = 'ltr'
    const row = document.createElement('div'); row.className = 'dlg-row'
    const ok = document.createElement('button'); ok.className = 'btn primary'; ok.textContent = T('dlgOk')
    const no = document.createElement('button'); no.className = 'btn ghost'; no.textContent = T('dlgCancel')
    row.append(ok, no); box.append(h, inp, row); back.append(box)
    const done = v => { back.remove(); resolve(v) }
    ok.onclick = () => done(inp.value)
    no.onclick = () => done(null)
    back.onmousedown = e => { if (e.target === back) done(null) }
    inp.onkeydown = e => {
      e.stopPropagation()
      if (e.key === 'Enter') done(inp.value)
      else if (e.key === 'Escape') done(null)
    }
    document.body.appendChild(back)
    inp.focus(); inp.select()
  })
}
async function copyText(txt) {
  try { await navigator.clipboard.writeText(txt); return true } catch (e) { }
  try {
    const ta = document.createElement('textarea')
    ta.value = txt; ta.style.cssText = 'position:fixed;left:-9999px;opacity:0'
    document.body.appendChild(ta); ta.select()
    const ok = document.execCommand('copy'); ta.remove()
    return ok
  } catch (e) { return false }
}

function applyStatus(st) {
  SYS.cpus = st.cpus || SYS.cpus
  SYS.ramMB = st.ramMB || 0
  SYS.maxHash = st.maxHash || SYS.maxHash
  SYS.enginesDir = st.enginesDir || SYS.enginesDir
  if (st.engineName) SYS.engineName = st.engineName
  if (st.alive) setPill('ok', st.engineName)
  else if (st.sleeping) { setPill('ok', st.engineName); $('#enginePill').title = T('engineSleeping') }
  else if (st.starting) setPill('load', T('engineLoading'))
}

// the page keeps this stream open; when the window is closed the program notices and exits
function openSession() { try { new EventSource('/api/session') } catch (e) { } }

async function waitEngine() {
  for (let i = 0; i < 90; i++) {
    let st
    try { st = await fetchStatus() } catch (e) { await sleep(500); continue }
    applyStatus(st)
    if (st.alive || st.sleeping) return true
    if (!st.starting && !st.engineName && i >= 2) {
      setPill('off', T('noEngine'))
      $('#analysisHint').textContent = T('noEngineHelp', { dir: SYS.enginesDir || 'engines' })
      $('#analysisHint').hidden = false
      return false
    }
    await sleep(500)
  }
  return false
}


/* ======================================================================
   BOARD EDITOR — any position: pieces, side to move, castling rights
   The editor works on the big board so what you build is what you get.
   ====================================================================== */
const ED = { on: false, grid: {}, turn: 'w', castle: { K: false, Q: false, k: false, q: false }, sel: 'move', pick: '' }
const ED_CASTLE_REQ = { K: ['e1', 'h1', 'wk', 'wr'], Q: ['e1', 'a1', 'wk', 'wr'], k: ['e8', 'h8', 'bk', 'br'], q: ['e8', 'a8', 'bk', 'br'] }
const ED_PIECES = ['wk', 'wq', 'wr', 'wb', 'wn', 'wp', 'bk', 'bq', 'br', 'bb', 'bn', 'bp']

function edFromFen(fen) {
  const parts = String(fen || START).trim().split(/\s+/)
  const rows = (parts[0] || '').split('/')
  const grid = {}
  for (let r = 0; r < 8; r++) {
    let f = 0
    for (const ch of rows[r] || '') {
      if (/\d/.test(ch)) { f += parseInt(ch, 10); continue }
      if (!/[kqrbnpKQRBNP]/.test(ch) || f > 7) continue
      grid[FILES[f] + (8 - r)] = (ch === ch.toUpperCase() ? 'w' : 'b') + ch.toLowerCase()
      f++
    }
  }
  ED.grid = grid
  ED.turn = parts[1] === 'b' ? 'b' : 'w'
  const c = parts[2] || '-'
  ED.castle = { K: c.includes('K'), Q: c.includes('Q'), k: c.includes('k'), q: c.includes('q') }
  ED.pick = ''
}

function edFen() {
  const rows = []
  for (let r = 8; r >= 1; r--) {
    let line = '', empty = 0
    for (const f of FILES) {
      const c = ED.grid[f + r]
      if (!c) { empty++; continue }
      if (empty) { line += empty; empty = 0 }
      line += c[0] === 'w' ? c[1].toUpperCase() : c[1]
    }
    if (empty) line += empty
    rows.push(line)
  }
  let cast = ''
  if (ED.castle.K) cast += 'K'
  if (ED.castle.Q) cast += 'Q'
  if (ED.castle.k) cast += 'k'
  if (ED.castle.q) cast += 'q'
  return rows.join('/') + ' ' + ED.turn + ' ' + (cast || '-') + ' - 0 1'
}

function edCastleOk(r) {
  const [ksq, rsq, kc, rc] = ED_CASTLE_REQ[r]
  return ED.grid[ksq] === kc && ED.grid[rsq] === rc
}

// a legal position never has the side that just moved still in check
function edKingInCheck(fen) {
  const parts = String(fen).split(' ')
  const other = parts[1] === 'w' ? 'b' : 'w'
  try {
    const probe = new Chess([parts[0], other, '-', '-', '0', '1'].join(' '))
    return probe.inCheck()
  } catch (e) { return false }
}

function edPalette() {
  const el = $('#edPalette')
  const btn = (val, title, inner) => `<button type="button" class="ed-p ${ED.sel === val ? 'active' : ''}" data-sel="${val}" title="${esc(title)}">${inner}</button>`
  el.innerHTML =
    btn('move', T('edMove'), '<span class="ed-ico">✥</span>') +
    ED_PIECES.map(c => btn(c, T('edPiece'), `<img src="${pieceSrc(c)}" alt="" draggable="false">`)).join('') +
    btn('erase', T('edErase'), '<span class="ed-ico">⌫</span>')
  el.querySelectorAll('button').forEach(b => {
    b.onclick = () => { ED.sel = b.dataset.sel; ED.pick = ''; edPalette(); edSync(); if (ED.on) renderEditorBoard() }
  })
}

function edSync() {
  if (!ED.on) return
  $('#edFen').textContent = edFen()
  document.querySelectorAll('#edTurn button').forEach(b => b.classList.toggle('active', b.dataset.turn === ED.turn))
  document.querySelectorAll('#edCastle button').forEach(b => {
    const r = b.dataset.r
    b.classList.toggle('active', !!ED.castle[r])
    b.disabled = !ED.castle[r] && !edCastleOk(r)
  })
}

function renderEditorBoard() {
  const flipped = S.flipped
  for (let i = 0; i < 64; i++) {
    const r = i >> 3, c = i & 7
    const file = flipped ? 7 - c : c, rank = flipped ? r + 1 : 8 - r
    const name = FILES[file] + rank
    const el = squares[i]
    if (el._name !== name) {
      el._name = name
      el.dataset.sq = name
      el.classList.toggle('light', (file + rank) % 2 === 0)
      el.classList.toggle('dark', (file + rank) % 2 !== 0)
      if (r === 7) { if (!el._cf) { el._cf = document.createElement('span'); el._cf.className = 'coord f'; el.appendChild(el._cf) } el._cf.textContent = name[0] }
      if (c === 0) { if (!el._cr) { el._cr = document.createElement('span'); el._cr.className = 'coord r'; el.appendChild(el._cr) } el._cr.textContent = name[1] }
    }
    const code = ED.grid[name] || ''
    if (el._piece !== code) setPiece(el, code)
    const sel = ED.pick === name
    const flags = sel ? 's' : ''
    if (el._flags !== flags) {
      el._flags = flags
      el.classList.toggle('sel', sel)
      el.classList.toggle('last', false)
      el.classList.toggle('check', false)
      el.classList.toggle('cap', false)
      el.classList.toggle('own', false)
      if (el._dot) { el._dot.remove(); el._dot = null }
    }
  }
  $('#turnTxt').textContent = ED.turn === 'w' ? T('white') : T('black')
  arrowsEl.innerHTML = ''
  badgeEl.hidden = true
  edSync()
}

function edEnter() {
  if (ED.on) return
  edFromFen(fenOfView())
  ED.on = true
  stopLive(); clearEvalPanel()
  $('#promo').hidden = true
  edPalette()
  renderEditorBoard()
}

function edClick(name, erase) {
  if (erase || ED.sel === 'erase') {
    delete ED.grid[name]
  } else if (ED.sel === 'move') {
    if (ED.pick === name) ED.pick = ''
    else if (ED.pick) {
      const c = ED.grid[ED.pick]
      delete ED.grid[ED.pick]
      if (c) ED.grid[name] = c
      ED.pick = ''
    } else if (ED.grid[name]) ED.pick = name
  } else {
    ED.grid[name] = ED.sel
    ED.pick = ''
  }
  renderEditorBoard()
}

function edApply() {
  let wk = 0, bk = 0
  for (const [sq, c] of Object.entries(ED.grid)) {
    if (c[1] === 'k') { if (c[0] === 'w') wk++; else bk++ }
    if (c[1] === 'p' && (sq[1] === '1' || sq[1] === '8')) { toast(T('edPawnRank')); return }
  }
  if (wk !== 1 || bk !== 1) { toast(T('edNeedKings')); return }
  if (edKingInCheck(edFen())) { toast(T('edIllegalPos')); return }
  let dropped = false
  for (const r of ['K', 'Q', 'k', 'q']) if (ED.castle[r] && !edCastleOk(r)) { ED.castle[r] = false; dropped = true }
  const fen = edFen()
  let g
  try { g = new Chess(fen) } catch (e) { toast(T('badFen')); return }
  ED.on = false; ED.pick = ''
  resetGame(g.fen())
  renderBoard(); renderMoves(true); clearEvalPanel(); requestLive(0)
  switchTab('analysis')
  toast(dropped ? T('edCastleDropped') : T('edApplied'))
}

$('#edPalette').addEventListener('click', e => { if (e.target.closest('button')) return })
$('#edTurn').onclick = e => {
  const b = e.target.closest('button'); if (!b) return
  ED.turn = b.dataset.turn
  edSync()
}
$('#edCastle').onclick = e => {
  const b = e.target.closest('button'); if (!b) return
  const r = b.dataset.r
  if (!ED.castle[r] && !edCastleOk(r)) { toast(T('edCastleNeed')); return }
  ED.castle[r] = !ED.castle[r]
  edSync()
}
$('#edApply').onclick = () => edApply()
$('#edClear').onclick = () => { ED.grid = {}; ED.pick = ''; ED.castle = { K: false, Q: false, k: false, q: false }; ED.turn = 'w'; renderEditorBoard() }
$('#edStart').onclick = () => { edFromFen(START); renderEditorBoard() }
$('#edFromGame').onclick = () => { edFromFen(fenOfView()); renderEditorBoard() }
$('#edCopy').onclick = async () => { if (await copyText(edFen())) toast(T('copied')); else await askText('FEN', edFen()) }
$('#btnEditor').onclick = () => switchTab('editor')

/* ======================================================================
   LIVE WATCH — follow a Chess.com player: online state, games in
   progress and every new finished game (auto-review optional)
   ====================================================================== */
const LV = {
  user: '', on: false, timer: null, every: 20, busy: false, ctl: null,
  data: null, first: true, seen: new Set(), feed: [], auto: false,
  viewed: '', reviewing: false, ongoing: [], recent: [], hist: []
}

const lvOpp = g => g.myColor === 'white' ? g.black.username : g.white.username
const lvTc = tc => T('cc_' + (tc || 'rapid'))
const lvClock = () => new Date().toTimeString().slice(0, 5)
const lvRes = g => g.myResult === 'win' ? '1-0' : g.myResult === 'loss' ? '0-1' : '½-½'
const lvMoveCount = pgn => {
  const m = String(pgn || '').split('\n').find(l => l.trim() && !l.startsWith('[')) || ''
  return (m.match(/\d+\./g) || []).length
}

function lvSave() {
  try { localStorage.setItem('cfp-live-' + LV.user.toLowerCase(), JSON.stringify({ feed: LV.feed.slice(0, 60), seen: [...LV.seen].slice(-80) })) } catch (e) { }
}
function lvLoad() {
  try {
    const d = JSON.parse(localStorage.getItem('cfp-live-' + LV.user.toLowerCase()) || 'null')
    LV.feed = (d && d.feed) || []
    LV.seen = new Set((d && d.seen) || [])
  } catch (e) { LV.feed = []; LV.seen = new Set() }
  LV.first = LV.seen.size === 0
}
function lvSaveOpts() {
  try { localStorage.setItem('cfp-live-opts', JSON.stringify({ user: LV.user, every: LV.every, auto: LV.auto })) } catch (e) { }
}
function lvLoadOpts() {
  try {
    const o = JSON.parse(localStorage.getItem('cfp-live-opts') || 'null')
    if (!o) return
    LV.user = o.user || ''
    LV.every = clamp(parseInt(o.every, 10) || 20, 10, 60)
    LV.auto = !!o.auto
    $('#lvUser').value = LV.user
    $('#lvEvery').value = String(LV.every)
    $('#lvAuto').checked = LV.auto
  } catch (e) { }
}

function lvEvent(kind, text, url, game) {
  LV.feed.unshift({ t: Date.now() / 1000, kind, text, url: url || '', game: game || null })
  if (LV.feed.length > 60) LV.feed.length = 60
  lvSave()
  lvRenderFeed()
}

function lvOnShow() { lvRenderCard(); lvRenderNow(); lvRenderFeed(); lvRenderHist() }

function lvLoadHist() {
  try { LV.hist = JSON.parse(localStorage.getItem('cfp-live-hist') || '[]').filter(x => typeof x === 'string') } catch (e) { LV.hist = [] }
}
function lvSaveHist() {
  try { localStorage.setItem('cfp-live-hist', JSON.stringify(LV.hist.slice(0, 8))) } catch (e) { }
}
function lvPushHist(user) {
  LV.hist = [user, ...LV.hist.filter(x => x.toLowerCase() !== user.toLowerCase())].slice(0, 8)
  lvSaveHist(); lvRenderHist()
}
function lvRenderHist() {
  const el = $('#lvHist')
  if (!el) return
  el.innerHTML = LV.hist.length
    ? LV.hist.map(u => `<button type="button" class="lv-chip ${u.toLowerCase() === LV.user.toLowerCase() && LV.on ? 'active' : ''}" data-u="${esc(u)}">${esc(u)}</button>`).join('')
    : ''
}
$('#lvHist').addEventListener('click', e => {
  const b = e.target.closest('.lv-chip'); if (!b) return
  const u = b.dataset.u
  $('#lvUser').value = u
  if (LV.on) lvStop()
  LV.user = u
  lvToggle()
})

function lvToggle() {
  if (LV.on) { lvStop(); return }
  const user = ($('#lvUser').value || '').trim()
  if (!user) { toast(T('ccErrUser')); return }
  if (user.toLowerCase() !== LV.user.toLowerCase()) { LV.user = user; lvLoad() } else LV.user = user
  lvPushHist(user)
  LV.on = true
  LV.data = null
  LV.reviewing = false
  $('#lvToggle').textContent = '■ ' + T('lvStop')
  $('#lvToggle').classList.remove('primary'); $('#lvToggle').classList.add('ghost')
  $('#lvHint').textContent = T('lvWatching')
  lvSaveOpts()
  lvPoll()
}
function lvStop() {
  LV.on = false
  clearTimeout(LV.timer); LV.timer = null
  if (LV.ctl) { try { LV.ctl.abort() } catch (e) { } LV.ctl = null }
  $('#lvToggle').textContent = '▶ ' + T('lvStart')
  $('#lvToggle').classList.add('primary'); $('#lvToggle').classList.remove('ghost')
  $('#lvHint').textContent = T('lvStopped')
}

async function lvPoll() {
  if (!LV.on) return
  clearTimeout(LV.timer)
  if (LV.ctl) { try { LV.ctl.abort() } catch (e) { } }
  LV.ctl = new AbortController()
  const next = () => { if (LV.on) LV.timer = setTimeout(lvPoll, LV.every * 1000) }
  let d
  try {
    const r = await fetch('/api/chesscom/live?username=' + encodeURIComponent(LV.user), { signal: LV.ctl.signal, headers: { Accept: 'application/json' } })
    d = await r.json()
  } catch (e) { next(); return }
  if (!d.ok) {
    $('#lvCard').hidden = true
    $('#lvHint').textContent = ccErr(d.error)
    next(); return
  }
  lvApply(d)
  next()
}

function lvApply(d) {
  const prev = (LV.data && LV.data.ongoing) || []
  const ongoing = d.ongoing || []
  const recent = d.recent || []
  const first = LV.first
  const prevBy = new Map(prev.map(g => [g.uuid, g]))

  for (const g of ongoing) {
    const old = prevBy.get(g.uuid)
    if (!old) { if (!first) lvEvent('start', T('lvEvStart', { opp: lvOpp(g), tc: lvTc(g.timeClass) }), g.url, null) }
    else {
      const n = lvMoveCount(g.pgn), pn = lvMoveCount(old.pgn)
      if (n > pn && !first) lvEvent('move', T('lvEvMove', { opp: lvOpp(g), n }), g.url, null)
      if (g.pgn && g.pgn !== old.pgn && LV.viewed === g.uuid) lvOpenPgn(g, { keep: true })
    }
  }
  for (const g of prev) {
    if (!ongoing.some(x => x.uuid === g.uuid) && !first) lvEvent('stop', T('lvEvStop', { opp: lvOpp(g) }), g.url, null)
  }
  for (const g of recent) {
    if (LV.seen.has(g.url)) continue
    LV.seen.add(g.url)
    if (first) continue
    lvEvent('end', T('lvEvEnd', { white: g.white.username, black: g.black.username, res: lvRes(g) }), g.url, g)
    if (LV.auto && g.pgn && !LV.reviewing && !S.analysingAll) lvAutoReview(g)
  }
  if (LV.seen.size > 400) LV.seen = new Set([...LV.seen].slice(-200))
  LV.first = false
  LV.data = d
  LV.ongoing = ongoing
  LV.recent = recent
  lvSave()
  lvRenderCard()
  lvRenderNow()
  lvRenderFeed()
}

function lvRenderCard() {
  const card = $('#lvCard'), d = LV.data
  if (!d) { card.hidden = true; return }
  const pr = d.profile || {}, rt = d.ratings || {}
  const flag = (pr.country || '').split('/').pop()
  const on = !!d.online
  const rates = ['rapid', 'blitz', 'bullet', 'daily'].map(k => {
    const r = rt[k] && rt[k].rating
    return r ? `<span class="cc-rate">${esc(T('cc_' + k))} <b>${r}</b></span>` : ''
  }).join('')
  card.innerHTML = `
    <div class="lv-av"><img class="cc-avatar" src="${esc(pr.avatar || '')}" alt="" onerror="this.style.visibility='hidden'">
      <span class="lv-dot ${on ? 'on' : 'off'}"></span></div>
    <div style="min-width:0;flex:1">
      <div class="cc-pname">${pr.title ? `<span class="ttl">${esc(pr.title)}</span>` : ''}${esc(pr.name || pr.username || d.username)}</div>
      <div class="cc-pmeta">${esc(d.username)}${flag ? ' · ' + esc(flag) : ''} · <span class="${on ? 'lv-on' : 'lv-off'}">${on ? T('lvOnline') : T('lvOffline')}</span></div>
      <div class="cc-rates">${rates}</div>
    </div>
    <div class="lv-when" dir="ltr">${lvClock()}</div>`
  card.hidden = false
  $('#lvCount').textContent = (LV.ongoing.length ? LV.ongoing.length + ' ●' : '')
  $('#lvHint').textContent = d.partial ? T('lvPartial') : T('lvWatching')
}

function lvRow(g, kind, i) {
  const me = g.myColor === 'white' ? 'w' : 'b'
  const w = `<span class="${me === 'w' ? 'me' : ''}">${esc(g.white.username)}</span><span class="rt">${g.white.rating || ''}</span>`
  const b = `<span class="${me === 'b' ? 'me' : ''}">${esc(g.black.username)}</span><span class="rt">${g.black.rating || ''}</span>`
  const moves = lvMoveCount(g.pgn)
  const left = kind === 'now'
    ? `<span class="lv-live">● ${esc(T('lvPlaying'))}</span>`
    : `<span class="cc-res ${g.myResult}">${lvRes(g)}</span>`
  const btns = kind === 'now'
    ? `<button class="btn ghost lv-watch" data-kind="now" data-i="${i}" ${g.pgn ? '' : 'disabled'}>👁 ${esc(T('lvWatchNow'))}</button>
       <a class="btn ghost lv-ext" href="${esc(g.url)}" target="_blank" rel="noreferrer">↗</a>`
    : `<button class="btn primary lv-review" data-kind="done" data-i="${i}" ${g.pgn ? '' : 'disabled'}>🔍 ${esc(T('ccReviewFull'))}</button>
       <button class="btn ghost lv-watch" data-kind="done" data-i="${i}" ${g.pgn ? '' : 'disabled'}>👁</button>
       <a class="btn ghost lv-ext" href="${esc(g.url)}" target="_blank" rel="noreferrer">↗</a>`
  return `<div class="cc-row lv-row">
    <div class="cc-top"><span>${esc(lvTc(g.timeClass))}${g.timeControl ? ' · ' + esc(g.timeControl) : ''}${moves ? ' · ' + moves + ' ' + esc(T('moves')) : ''}</span>${left}</div>
    <div class="cc-pl">${w}<span class="vs">vs</span>${b}</div>
    <div class="cc-btns">${btns}</div>
  </div>`
}

function lvRenderNow() {
  const el = $('#lvNow')
  if (!LV.data) { el.innerHTML = ''; return }
  const parts = []
  if (LV.ongoing.length) {
    parts.push(`<div class="lv-sec">${esc(T('lvNowTitle'))}</div>`)
    parts.push(LV.ongoing.map((g, i) => lvRow(g, 'now', i)).join(''))
  }
  if (LV.recent.length) {
    parts.push(`<div class="lv-sec">${esc(T('lvRecentTitle'))}</div>`)
    parts.push(LV.recent.map((g, i) => lvRow(g, 'done', i)).join(''))
  }
  el.innerHTML = parts.join('')
}

function lvRenderFeed() {
  const el = $('#lvFeed')
  if (!LV.feed.length) { el.innerHTML = ''; return }
  const icon = { start: '▶', move: '♟', stop: '■', end: '🏁' }
  el.innerHTML = `<div class="lv-sec">${esc(T('lvFeedTitle'))}</div>` + LV.feed.map((e, i) => {
    const t = new Date(e.t * 1000).toTimeString().slice(0, 5)
    return `<div class="lv-ev ${e.kind}">
      <span class="lv-ic">${icon[e.kind] || '•'}</span>
      <span class="lv-ts" dir="ltr">${t}</span>
      <span class="lv-msg">${esc(e.text)}</span>
      ${e.game ? `<button class="linkbtn lv-feed-go" data-i="${i}">${esc(T('ccOpen'))}</button>` : (e.url ? `<a class="linkbtn" href="${esc(e.url)}" target="_blank" rel="noreferrer">↗</a>` : '')}
    </div>`
  }).join('')
}

function lvOpenPgn(g, opts = {}) {
  if (!g.pgn) return
  LV.viewed = g.uuid || ''
  loadPgnText(g.pgn, { live: true, quiet: true })
  const keep = opts.keep && S.moves.length && S.viewIdx >= S.moves.length - 1
  if (keep) { gotoIdx(S.moves.length) }
}

async function lvWatch(g) {
  if (!g.pgn) { toast(T('lvNoPgn')); return }
  ccWatchStop()
  lvOpenPgn(g)
  CC.current = null
  $('#frTitle').textContent = `${g.white.username} — ${g.black.username}`
  $('#frMeta').textContent = lvTc(g.timeClass)
  switchTab('analysis')
}

async function lvReview(g) {
  if (!g.pgn) { toast(T('lvNoPgn')); return }
  if (S.analysingAll || LV.reviewing) return
  LV.reviewing = true
  try {
    ccWatchStop()
    lvOpenPgn(g)
    CC.kind = $('#ccKind').value || 'quick'
    toast(T('ccReviewing'))
    await runReview(CC.kind)
    if (S.report) { renderFullReport(); switchTab('fullreview') }
  } catch (e) { } finally { LV.reviewing = false }
}

async function lvAutoReview(g) {
  LV.reviewing = true
  try {
    toast(T('lvAutoReviewing'))
    lvOpenPgn(g)
    CC.kind = $('#ccKind').value || 'quick'
    await runReview(CC.kind)
    if (S.report) { renderFullReport(); switchTab('fullreview') }
  } catch (e) { } finally { LV.reviewing = false }
}

$('#lvToggle').onclick = () => lvToggle()
$('#lvUser').addEventListener('keydown', e => { if (e.key === 'Enter') lvToggle() })
$('#lvEvery').onchange = e => { LV.every = clamp(parseInt(e.target.value, 10) || 20, 10, 60); lvSaveOpts(); if (LV.on) { clearTimeout(LV.timer); lvPoll() } }
$('#lvAuto').onchange = e => { LV.auto = e.target.checked; lvSaveOpts() }

$('#lvNow').addEventListener('click', async e => {
  const b = e.target.closest('button'); if (!b) return
  const g = (b.dataset.kind === 'now' ? LV.ongoing : LV.recent)[parseInt(b.dataset.i, 10)]
  if (!g) return
  if (b.classList.contains('lv-watch')) await lvWatch(g)
  else if (b.classList.contains('lv-review')) await lvReview(g)
})
$('#lvFeed').addEventListener('click', async e => {
  const b = e.target.closest('.lv-feed-go'); if (!b) return
  const ev = LV.feed[parseInt(b.dataset.i, 10)]
  if (ev && ev.game) await lvReview(ev.game)
})

async function boot() {
  initBoard(); preloadPieces()
  const savedLang = localStorage.getItem('chessis-lang') || (navigator.language || '').slice(0, 2)
  LANG = ['ar', 'en', 'zh'].includes(savedLang) ? savedLang : 'ar'
  $('#langSel').value = LANG
  rebuildView()
  applyLang(LANG)
  loadSettings()
  renderBoard(); renderMoves(); renderResLine()
  openSession()
  sounds.init().then(() => sounds.configure(S.settings.sound, S.settings.volume / 100))
  loadBots(); loadEngineList()
  lvLoadOpts(); edPalette(); lvRenderFeed(); lvLoadHist(); lvRenderHist()
  ensureOpenBook()
  if (location.search.includes('debug')) window.__cfp = { S, EV, engine, R, profile, ensureGrade, computeGrade, runReview, gotoIdx, putEval, getEval, SYS, sounds, loadPgnText, resetGame, BOTS: () => BOTS, ED, LV, edFen, lvPoll }

  const ready = await waitEngine()
  loadEngineList()
  if (ready) {
    loadDevice()
    // first launch on this machine: a 1.5 s speed test picks the right profile
    if (!S.device && S.settings.mode === 'auto') await testDevice()
    showDeviceInfo(); renderResLine(); syncSettingsUI()
    requestLive(0)
  }
}
boot()

/* ======================================================================
   CHESS.COM — player games browser, watch + evaluate, archive and the
   full game review (every move grouped by grade, with counts).
   ====================================================================== */
const CC = {
  user: '', games: [], offset: 0, hasMore: false, player: null,
  current: null, kind: 'quick', watching: false, watchIdx: 0, watchTimer: null,
  busy: false, loaded: false, archive: [], arPlayer: '', lastPgn: ''
}

const ccApi = async path => {
  const r = await fetch(path, { headers: { 'Accept': 'application/json' } })
  return r.json()
}
const ccResTxt = r => r === 'win' ? T('ccWin') : r === 'loss' ? T('ccLoss') : T('ccDraw')
const ccErr = code => code === 'not_found' ? T('ccErrNotFound') : code === 'rate_limited' ? T('ccErrRate') : code === 'no_username' ? T('ccErrUser') : T('ccErrNetwork')

function ccSetStatus(s) { $('#ccStatus').textContent = s || '' }

async function ccSearch(more = false) {
  const user = ($('#ccUser').value || '').trim()
  if (!user) { ccSetStatus(T('ccErrUser')); return }
  if (CC.busy) return
  CC.busy = true
  CC.user = user
  if (!more) { CC.games = []; CC.offset = 0; CC.player = null; $('#ccGames').innerHTML = ''; $('#ccPlayer').hidden = true }
  ccSetStatus(T('ccLoading'))
  $('#ccSearch').disabled = true
  try {
    if (!more || !CC.player) {
      const p = await ccApi('/api/chesscom/player?username=' + encodeURIComponent(user))
      if (!p.ok) { ccSetStatus(ccErr(p.error)); return }
      CC.player = p
      ccRenderPlayer(p)
    }
    const lim = 20
    const q = new URLSearchParams({
      username: user, limit: String(lim), offset: String(CC.offset),
      class: $('#ccClass').value, result: $('#ccResult').value
    })
    const d = await ccApi('/api/chesscom/games?' + q.toString())
    if (!d.ok) { ccSetStatus(ccErr(d.error)); return }
    CC.games = more ? CC.games.concat(d.items) : d.items
    CC.offset = CC.games.length
    CC.hasMore = !!d.hasMore
    ccRenderGames()
    ccSetStatus(CC.games.length ? T('ccCount', { n: CC.games.length }) : T('ccNoGames'))
    $('#ccMoreRow').hidden = !CC.hasMore
  } catch (e) {
    ccSetStatus(T('ccErrNetwork'))
  } finally {
    CC.busy = false
    $('#ccSearch').disabled = false
  }
}

function ccRenderPlayer(p) {
  const pr = p.profile || {}, rt = p.ratings || {}
  const flag = (pr.country || '').split('/').pop()
  const rates = ['rapid', 'blitz', 'bullet', 'daily'].map(k => {
    const r = rt[k] && rt[k].rating
    return r ? `<span class="cc-rate">${T('cc_' + k)} <b>${r}</b></span>` : ''
  }).join('')
  $('#ccPlayer').innerHTML = `
    <img class="cc-avatar" src="${esc(pr.avatar || '')}" alt="" onerror="this.style.visibility='hidden'">
    <div style="min-width:0">
      <div class="cc-pname">${pr.title ? `<span class="ttl">${esc(pr.title)}</span>` : ''}${esc(pr.name || pr.username || '')}</div>
      <div class="cc-pmeta">${esc(pr.username || '')}${flag ? ' · ' + esc(flag) : ''}${pr.location ? ' · ' + esc(pr.location) : ''}</div>
      <div class="cc-rates">${rates}</div>
    </div>`
  $('#ccPlayer').hidden = false
}

function ccRenderGames() {
  const el = $('#ccGames')
  if (!CC.games.length) { el.innerHTML = ''; return }
  el.innerHTML = CC.games.map((g, i) => {
    const me = g.myColor === 'white' ? 'w' : 'b'
    const w = `<span class="${me === 'w' ? 'me' : ''}">${esc(g.white.username)}</span><span class="rt">${g.white.rating || ''}</span>`
    const b = `<span class="${me === 'b' ? 'me' : ''}">${esc(g.black.username)}</span><span class="rt">${g.black.rating || ''}</span>`
    return `<div class="cc-row" data-i="${i}">
      <div class="cc-top"><span>${esc(g.date)}</span><span>${esc(T('cc_' + (g.timeClass || 'rapid')))} · ${esc(g.timeControl || '')}${g.rated ? ' · ' + T('ccRated') : ''}</span><span class="cc-res ${g.myResult}">${ccResTxt(g.myResult)}</span></div>
      <div class="cc-pl">${w}<span class="vs">vs</span>${b}</div>
      ${g.opening ? `<div class="cc-open" title="${esc(g.opening)}">${esc(g.opening)}${g.eco ? ' · ' + esc(g.eco) : ''}</div>` : ''}
      <div class="cc-btns">
        <button class="btn ghost cc-watch" data-i="${i}">▶ ${T('ccWatch')}</button>
        <button class="btn primary cc-review" data-i="${i}">🔍 ${T('ccReviewFull')}</button>
      </div>
    </div>`
  }).join('')
}

$('#ccSearch').onclick = () => ccSearch(false)
$('#ccUser').addEventListener('keydown', e => { if (e.key === 'Enter') ccSearch(false) })
$('#ccClass').onchange = () => ccSearch(false)
$('#ccResult').onchange = () => ccSearch(false)
$('#ccMore').onclick = () => ccSearch(true)
$('#ccWide').onclick = () => document.querySelector('aside.panel').classList.toggle('wide')
$('#frWide').onclick = () => document.querySelector('aside.panel').classList.toggle('wide')
$('#ccWatchSpeed').oninput = () => { const t = $('#ccWatchTxt'); if (CC.watching) t.dataset.speed = String(ccWatchDelay()) }

$('#ccGames').addEventListener('click', async e => {
  const w = e.target.closest('.cc-watch'), r = e.target.closest('.cc-review')
  if (!w && !r) return
  const i = parseInt((w || r).dataset.i, 10)
  const game = CC.games[i]
  if (!game) return
  CC.kind = $('#ccKind').value || 'quick'
  ccOpenGame(game)
  if (w) { ccWatchStart() } else { await ccRunReview() }
})

function ccOpenGame(game) {
  ccWatchStop()
  CC.current = null
  CC.loaded = false
  loadPgnText(game.pgn)
  CC.current = game
  gotoIdx(0)
  $('#frTitle').textContent = `${game.white.username} — ${game.black.username}`
  $('#frMeta').textContent = `${game.date} · ${T('cc_' + (game.timeClass || 'rapid'))} · ${game.myResult === 'win' ? '1-0' : game.myResult === 'loss' ? '0-1' : '½-½'}`
  $('#frGroups').innerHTML = ''
  $('#frHint').hidden = false
}

/* ---------------- watch: step through the game, engine evaluates each move ---------------- */
function ccWatchDelay() {
  const v = parseInt($('#ccWatchSpeed').value, 10) || 100
  return Math.max(220, 2600 - (v - 40) * 11)
}
function ccWatchStop() {
  CC.watching = false
  clearTimeout(CC.watchTimer); CC.watchTimer = null
  $('#ccWatchBar').hidden = true
}
function ccWatchStart() {
  if (!S.moves.length) return
  ccWatchStop()
  CC.watching = true
  CC.watchIdx = 0
  $('#ccWatchBar').hidden = false
  $('#ccWatchTxt').textContent = '0/' + S.moves.length
  gotoIdx(0)
  CC.watchTimer = setTimeout(ccWatchStep, 400)
}
function ccWatchStep() {
  if (!CC.watching) return
  if (CC.watchIdx >= S.moves.length) { ccWatchStop(); renderBoard(); return }
  CC.watchIdx++
  gotoIdx(CC.watchIdx, { sound: true })       // gotoIdx → requestLive → live evaluation
  $('#ccWatchTxt').textContent = CC.watchIdx + '/' + S.moves.length
  const m = S.moves[CC.watchIdx - 1]
  if (m && m.grade) renderFullReport()
  CC.watchTimer = setTimeout(ccWatchStep, ccWatchDelay())
}
$('#ccWatchStop').onclick = () => { ccWatchStop(); renderBoard() }
$('#btnNew').addEventListener('click', () => { CC.current = null; CC.lastPgn = ''; ccWatchStop() })
$('#pgnFile').addEventListener('change', () => { CC.current = null; ccWatchStop() })

/* ---------------- full review of the loaded game ---------------- */
async function ccRunReview() {
  if (!S.moves.length) { toast(T('analysisHint')); return }
  if (S.analysingAll) return
  ccWatchStop()
  CC.kind = $('#ccKind').value || 'quick'
  toast(T('ccReviewing'))
  await runReview(CC.kind)
  if (!S.report) return
  renderFullReport()
  switchTab('fullreview')
}

const CC_GROUP_ORDER = ['brilliant', 'great', 'best', 'excellent', 'good', 'book', 'forced', 'inaccuracy', 'mistake', 'miss', 'blunder', 'missedwin']

function renderFullReport() {
  const groups = {}
  let graded = 0
  S.moves.forEach((m, i) => {
    if (!m.grade || !m.grade.key) return
    graded++
    ;(groups[m.grade.key] = groups[m.grade.key] || []).push(i)
  })
  const sum = R.summarize(S.moves)
  $('#frAccW').textContent = sum.w.acc === null ? '—' : sum.w.acc.toFixed(1) + '%'
  $('#frAccB').textContent = sum.b.acc === null ? '—' : sum.b.acc.toFixed(1) + '%'
  const groupsEl = $('#frGroups'), hintEl = $('#frHint'), sumEl = $('#frSum')
  if (!graded) { groupsEl.innerHTML = ''; sumEl.innerHTML = ''; hintEl.hidden = false; return }
  hintEl.hidden = true
  const cnt = k => (groups[k] || []).length
  sumEl.innerHTML = `
    <span class="fr-chip"><b>${graded}</b>${esc(T('frGraded'))}</span>
    <span class="fr-chip bad"><b>${cnt('blunder')}</b>${esc(T('g_blunder'))}</span>
    <span class="fr-chip warn"><b>${cnt('mistake')}</b>${esc(T('g_mistake'))}</span>
    <span class="fr-chip acc"><b>${cnt('inaccuracy')}</b>${esc(T('g_inaccuracy'))}</span>`
  groupsEl.innerHTML = CC_GROUP_ORDER.map(key => {
    const idxs = groups[key] || []
    const w = idxs.filter(i => S.moves[i].color === 'w').length
    const b = idxs.length - w
    return `<div class="fr-g collapsed" data-key="${key}">
      <button class="fr-gh ${idxs.length ? '' : 'empty'}" type="button">
        ${gradeIcon(key, 'gi')}
        <span class="fr-name">${esc(T('g_' + key))}</span>
        <span class="fr-n">${idxs.length}</span>
        <span class="fr-split"><bdi>${esc(T('ccShortW'))} ${w}</bdi> · <bdi>${esc(T('ccShortB'))} ${b}</bdi></span>
        <span class="fr-caret">▾</span>
      </button>
      <div class="fr-moves">${idxs.map(i => {
        const m = S.moves[i]
        const no = Math.floor(i / 2) + 1
        const loss = m.grade.loss ? Math.round(m.grade.loss) : 0
        return `<div class="fr-mv ${m.color}" data-i="${i}"><span class="no">${no}${m.color === 'w' ? '.' : '…'}</span><span>${esc(m.san)}</span>${loss ? `<span class="loss">−${loss}</span>` : ''}</div>`
      }).join('')}</div>
    </div>`
  }).join('')
}

$('#frExpandAll').onclick = () => {
  const all = [...$('#frGroups').querySelectorAll('.fr-g')]
  const anyOpen = all.some(g => !g.classList.contains('collapsed'))
  all.forEach(g => g.classList.toggle('collapsed', anyOpen))
  $('#frExpandAll').textContent = anyOpen ? T('frExpandAll') : T('frCollapseAll')
}

$('#frGroups').addEventListener('click', e => {
  const gh = e.target.closest('.fr-gh')
  if (gh && !e.target.closest('.fr-mv')) {
    const g = gh.parentElement
    if (!g.querySelector('.fr-moves').children.length) return
    g.classList.toggle('collapsed')
    return
  }
  const mv = e.target.closest('.fr-mv')
  if (!mv) return
  gotoIdx(parseInt(mv.dataset.i, 10) + 1, { sound: true })
  $('#frGroups').querySelectorAll('.fr-mv.cur').forEach(x => x.classList.remove('cur'))
  mv.classList.add('cur')
})

/* ---------------- archive ---------------- */
async function ccLoadArchive() {
  const d = await ccApi('/api/archive/list' + (CC.arPlayer ? '?player=' + encodeURIComponent(CC.arPlayer) : ''))
  CC.archive = d.items || []
  const sel = $('#arPlayer')
  const cur = CC.arPlayer
  sel.innerHTML = `<option value="">${esc(T('ccAllPlayers'))}</option>` + (d.players || [])
    .map(p => `<option value="${esc(p)}" ${p === cur ? 'selected' : ''}>${esc(p)}</option>`).join('')
  ccRenderArchive()
}
function ccRenderArchive() {
  const el = $('#arList')
  $('#arHint').hidden = CC.archive.length > 0
  if (!CC.archive.length) { el.innerHTML = ''; return }
  el.innerHTML = CC.archive.map(g => {
    const rv = g.review || {}
    const counts = rv.counts || {}
    const top = CC_GROUP_ORDER.filter(k => (counts.w?.[k] || 0) + (counts.b?.[k] || 0) > 0)
      .map(k => `${T('g_' + k)} ${(counts.w?.[k] || 0) + (counts.b?.[k] || 0)}`).join(' · ')
    return `<div class="cc-row ar-row" data-id="${esc(g.id)}">
      <div class="cc-top"><span>${esc(g.date || '')}</span><span>${esc(T('cc_' + (g.timeClass || 'rapid')))}</span><span class="cc-res ${g.result || ''}">${g.result ? ccResTxt(g.result) : ''}</span></div>
      <div class="cc-pl"><span>${esc(g.white || '')}</span><span class="vs">vs</span><span>${esc(g.black || '')}</span></div>
      <div class="cc-open">${rv.wAcc != null ? `${T('ccAccuracy')} ${rv.wAcc.toFixed(0)}% / ${rv.bAcc.toFixed(0)}%` : ''} ${esc(top)}</div>
      <div class="cc-btns ar-item" style="display:flex;flex-direction:row">
        <button class="btn ghost ar-open" data-id="${esc(g.id)}">${T('ccOpen')}</button>
        <button class="btn ghost ar-del" data-id="${esc(g.id)}">🗑</button>
      </div>
    </div>`
  }).join('')
}
$('#arPlayer').onchange = e => { CC.arPlayer = e.target.value; ccLoadArchive() }
$('#arRefresh').onclick = () => ccLoadArchive()
$('#arList').addEventListener('click', async e => {
  const o = e.target.closest('.ar-open'), d = e.target.closest('.ar-del')
  if (o) { await ccOpenArchived(o.dataset.id); return }
  if (d) {
    await fetch('/api/archive/delete', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ id: d.dataset.id }) })
    ccLoadArchive()
  }
})

async function ccOpenArchived(id) {
  const d = await ccApi('/api/archive/game?id=' + encodeURIComponent(id))
  if (!d.ok) { toast(T('ccErrNetwork')); return }
  const g = d.game
  ccWatchStop()
  if (!g.myResult) g.myResult = g.result || ''
  CC.user = g.player || CC.user
  CC.current = g
  loadPgnText(g.pgn)
  const map = {}
  ;(g.review?.moves || []).forEach(m => { map[m.i] = m })
  S.moves.forEach((m, i) => {
    const r = map[i]
    if (r && r.key) m.grade = { key: r.key, loss: r.loss || 0, bestSan: r.bestSan || '' }
  })
  S.report = { kind: g.review?.kind || 'quick' }
  $('#frTitle').textContent = `${g.white || ''} — ${g.black || ''}`
  $('#frMeta').textContent = `${g.date || ''} · ${T('cc_' + (g.timeClass || 'rapid'))}`
  renderMoves(); renderReport(S.report.kind); renderFullReport()
  switchTab('fullreview')
  toast(T('ccRestored'))
}

function pgnHeader(txt, key) {
  const m = new RegExp('\\[' + key + '\\s+"([^"]*)"\\]').exec(txt || '')
  return m ? m[1] : ''
}

// Archive whatever was just reviewed: a Chess.com game, or a PGN the user
// loaded by hand (its metadata is read from the PGN headers).
async function ccAutoArchive(kind) {
  if (!S.moves.length) return
  const pgn = (CC.current && CC.current.pgn) || currentPgn()
  let g = CC.current
  if (!g) {
    const res = pgnHeader(pgn, 'Result')
    let h = 0
    for (let i = 0; i < pgn.length; i++) h = (h * 31 + pgn.charCodeAt(i)) | 0
    g = {
      uuid: 'pgn-' + (h >>> 0).toString(36), url: '',
      player: (pgnHeader(pgn, 'White') || '').toLowerCase(),
      white: pgnHeader(pgn, 'White'), black: pgnHeader(pgn, 'Black'),
      whiteRating: parseInt(pgnHeader(pgn, 'WhiteElo'), 10) || 0,
      blackRating: parseInt(pgnHeader(pgn, 'BlackElo'), 10) || 0,
      myColor: 'white', myResult: res === '1-0' ? 'win' : res === '0-1' ? 'loss' : 'draw',
      date: (pgnHeader(pgn, 'Date') || '').replace(/\./g, '-'),
      timeClass: '', timeControl: pgnHeader(pgn, 'TimeControl'),
      opening: '', eco: pgnHeader(pgn, 'ECO'), pgn
    }
  }
  await ccSaveReviewed(g, kind)
}

async function ccSaveReviewed(g, kind) {
  g = g || CC.current
  if (!g) return
  const sum = R.summarize(S.moves)
  // archive entries store the players as plain names, live Chess.com games as
  // {username, rating, result} objects — accept both.
  const wName = typeof g.white === 'string' ? g.white : (g.white?.username || '')
  const bName = typeof g.black === 'string' ? g.black : (g.black?.username || '')
  const wRate = typeof g.white === 'string' ? (g.whiteRating || 0) : (g.white?.rating || 0)
  const bRate = typeof g.black === 'string' ? (g.blackRating || 0) : (g.black?.rating || 0)
  const payload = {
    uuid: g.uuid || '', url: g.url || '', player: (CC.user || wName || '').toLowerCase(),
    white: wName, black: bName,
    whiteRating: wRate, blackRating: bRate,
    myColor: g.myColor || 'white', result: g.myResult || '',
    date: g.date || '', timeClass: g.timeClass || '', timeControl: g.timeControl || '',
    opening: g.opening || '', eco: g.eco || '',
    pgn: g.pgn || currentPgn(),
    review: {
      kind: kind || CC.kind,
      wAcc: sum.w.acc === null ? 0 : sum.w.acc,
      bAcc: sum.b.acc === null ? 0 : sum.b.acc,
      counts: { w: sum.w.counts, b: sum.b.counts },
      moves: S.moves.map((m, i) => ({ i, san: m.san, color: m.color, key: m.grade ? m.grade.key : null, loss: m.grade ? Math.round(m.grade.loss || 0) : 0, bestSan: m.grade?.bestSan || '' }))
    }
  }
  try {
    await fetch('/api/archive/save', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(payload) })
    toast(T('ccSaved'))
    if (document.querySelector('#pane-archive').classList.contains('active')) ccLoadArchive()
  } catch (e) { }
}

function currentPgn() {
  if (CC.lastPgn) return CC.lastPgn
  try {
    const g = new Chess(S.rootFen)
    for (const m of S.moves) g.move({ from: m.from, to: m.to, promotion: m.promotion })
    return g.pgn()
  } catch (e) { return '' }
}

/* lazy-load the two panes the first time they are opened */
document.querySelector('.tabs').addEventListener('click', e => {
  const t = e.target.closest('.tab')
  if (!t) return
  if (t.dataset.tab === 'archive') ccLoadArchive()
  if (t.dataset.tab === 'chesscom' && !CC.loaded) { CC.loaded = true; setTimeout(() => $('#ccUser').focus(), 100) }
})
