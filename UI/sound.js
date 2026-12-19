// Sound effects through the Web Audio API.
// Every file in the Sounds folder is fetched and decoded once; playing a sound
// afterwards is just a tiny buffer source — no <audio> elements, no re-decoding,
// almost no CPU and very low latency.
export class Sounds {
  constructor() {
    this.enabled = true
    this.volume = 0.7
    this.ctx = null
    this.gain = null
    this.buffers = new Map()
  }

  async init() {
    try {
      const Ctx = window.AudioContext || window.webkitAudioContext
      if (!Ctx) return
      const list = await (await fetch('/api/sounds')).json()
      this.ctx = new Ctx()
      this.gain = this.ctx.createGain()
      this.gain.gain.value = this.volume
      this.gain.connect(this.ctx.destination)
      await Promise.all(Object.entries(list.files || {}).map(async ([name, file]) => {
        try {
          const raw = await (await fetch('/Sounds/' + encodeURIComponent(file))).arrayBuffer()
          this.buffers.set(name, await this.ctx.decodeAudioData(raw))
        } catch (e) { /* unreadable file: that sound stays silent */ }
      }))
    } catch (e) { /* no audio available */ }
  }

  // browsers keep audio suspended until the first click / key press
  unlock() {
    if (this.ctx && this.ctx.state === 'suspended') this.ctx.resume().catch(() => {})
  }

  configure(enabled, volume) {
    this.enabled = !!enabled
    this.volume = Math.max(0, Math.min(1, Number(volume)))
    if (this.gain) this.gain.gain.value = this.volume
  }

  play(name) {
    if (!this.enabled || !this.ctx) return
    const buf = this.buffers.get(name)
    if (!buf) return
    this.unlock()
    const src = this.ctx.createBufferSource()
    src.buffer = buf
    src.connect(this.gain)
    src.start()
  }
}

// which sound belongs to a move (rec: {san, captured, promotion, flags})
export function soundFor(rec, over) {
  if (over) return 'game-end'
  if (/[+#]/.test(rec.san)) return 'check'
  if (rec.promotion) return 'promote'
  if (rec.flags && /[kq]/.test(rec.flags)) return 'castle'
  if (rec.captured) return 'capture'
  return 'move'
}
