// Talks to the local engine server.
//
// One engine process serves the whole window, so searches are scheduled here:
//   • "live" jobs (the position on the board) always win: a new one replaces
//     the old one at once and pre-empts any background job;
//   • "bg" jobs (grading a move, reviewing a game) wait their turn, run one at
//     a time, and are re-queued automatically if a live job pre-empts them.
// At most one search stream is open, which keeps the browser's connection
// budget and the engine's CPU use to the minimum.

export class EngineClient {
  constructor() {
    this.running = null
    this.queue = []
    this.liveWaiting = null
    this.seq = 0
    this.onBusy = null // optional (busy:boolean) callback
  }

  _url(fen, o) {
    const p = new URLSearchParams({
      fen,
      depth: String(o.depth || 0),
      multipv: String(o.multipv || 1),
      threads: String(o.threads || 0),
      hash: String(o.hash || 0)
    })
    if (o.movetime) p.set('movetime', String(o.movetime))
    if (o.syzygy) p.set('syzygy', o.syzygy)
    return '/api/analyze?' + p.toString()
  }

  _make(kind, fen, opts, handlers) {
    const job = { id: ++this.seq, kind, fen, opts, h: handlers || {}, state: 'waiting', es: null, map: new Map(), best: null }
    job.promise = new Promise(res => { job.resolve = res })
    job.cancel = () => this._cancel(job)
    return job
  }

  // Interactive search of the position on the board. handlers: {onInfo(map, info), onDone(result)}
  live(fen, opts, handlers) {
    this.cancelLive()
    const job = this._make('live', fen, opts, handlers)
    this.liveWaiting = job
    if (this.running && this.running.kind === 'bg') this._requeue(this.running)
    this._pump()
    return job
  }

  // Background search; resolves with {status, lines, depth, bestmove}
  bg(fen, opts) {
    const job = this._make('bg', fen, opts, {})
    this.queue.push(job)
    this._pump()
    return job
  }

  cancelLive() {
    if (this.liveWaiting) {
      const j = this.liveWaiting
      this.liveWaiting = null
      this._finish(j, 'cancelled')
    }
    if (this.running && this.running.kind === 'live') this._finish(this.running, 'cancelled')
  }

  cancelAll() {
    this.cancelLive()
    for (const j of this.queue.splice(0)) this._finish(j, 'cancelled')
    if (this.running) this._finish(this.running, 'cancelled')
  }

  _cancel(job) {
    if (job.state === 'waiting') {
      const i = this.queue.indexOf(job)
      if (i >= 0) this.queue.splice(i, 1)
      if (this.liveWaiting === job) this.liveWaiting = null
    }
    this._finish(job, 'cancelled')
  }

  _requeue(job) {
    if (job.es) { job.es.close(); job.es = null }
    if (this.running === job) this.running = null
    job.state = 'waiting'
    job.map = new Map()
    job.best = null
    this.queue.unshift(job)
  }

  _pump() {
    if (this.running) return
    let job = null
    if (this.liveWaiting) { job = this.liveWaiting; this.liveWaiting = null }
    else job = this.queue.shift()
    if (!job) { if (this.onBusy) this.onBusy(false); return }
    this._start(job)
  }

  _start(job) {
    job.state = 'running'
    this.running = job
    if (this.onBusy) this.onBusy(true)
    const es = new EventSource(this._url(job.fen, job.opts))
    job.es = es
    es.onmessage = ev => {
      if (job.es !== es) return
      let d
      try { d = JSON.parse(ev.data) } catch (e) { return }
      if (d.error) { this._finish(job, 'error', d.error); return }
      if (d.info) {
        job.map.set(d.info.multipv, d.info)
        if (job.h.onInfo) job.h.onInfo(job.map, d.info)
      }
      if (d.done) { job.best = d.bestmove; this._finish(job, 'done') }
    }
    es.onerror = () => { if (job.es === es) this._finish(job, 'error', 'conn') }
  }

  _finish(job, status, error) {
    if (job.state === 'done' || job.state === 'cancelled' || job.state === 'error') return
    const wasRunning = this.running === job
    job.state = status === 'done' ? 'done' : status === 'cancelled' ? 'cancelled' : 'error'
    if (job.es) { job.es.close(); job.es = null }
    if (wasRunning) this.running = null
    const lines = [...job.map.values()].sort((a, b) => a.multipv - b.multipv)
    const res = { status, error, lines, depth: lines.length ? lines[0].depth : 0, bestmove: job.best, fen: job.fen }
    job.resolve(res)
    if (job.h.onDone) { try { job.h.onDone(res) } catch (e) { console.error(e) } }
    if (wasRunning) queueMicrotask(() => this._pump())
  }
}

export async function getJSON(url) {
  const r = await fetch(url)
  return r.json()
}

export const fetchStatus = () => getJSON('/api/status')
export const runBench = (ms = 1500) => getJSON('/api/bench?ms=' + ms)
