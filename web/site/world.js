// The color of the whole page. A new color spills out from the mascot like ink
// that was dropped there, with a few drops ahead of the edge.
class World {
  constructor(canvas, color) {
    Object.assign(this, { canvas, base: color, color, spills: [], still: false }); this.x = canvas.getContext('2d');
    new ResizeObserver(() => { canvas.width = innerWidth; canvas.height = innerHeight; this.draw(performance.now()); }).observe(canvas);
  }
  spill(color, px, py, time = 950, edge = null) {
    if (color === this.color) return;
    this.color = color;
    if (this.still) { this.base = color; this.spills = []; return this.draw(0); }
    const drops = Array.from({ length: 11 }, (_, k) => ({ a: k * .571 + Math.random() * .4, far: 1.1 + Math.random() * .3, size: .035 + Math.random() * .07 }));
    const spill = { color, px, py, time, drops, turn: Math.random() * 6, from: performance.now() };
    // A wave of another color can run ahead of it.
    if (edge) { this.spills.push({ ...spill, color: edge }); spill.from += 150; }
    this.spills.push(spill);
    if (!this.running) { this.running = true; requestAnimationFrame(t => this.tick(t)); }
  }
  tick(now) {
    this.draw(now);
    if (this.spills.length) requestAnimationFrame(t => this.tick(t)); else this.running = false;
  }
  draw(now) {
    const { x, canvas: { width: w, height: h } } = this;
    // Everything under a finished spill is covered by it.
    const last = this.spills.findLastIndex(s => now - s.from >= s.time);
    if (last >= 0) { this.base = this.spills[last].color; this.spills.splice(0, last + 1); }
    x.fillStyle = this.base; x.fillRect(0, 0, w, h);
    for (const s of this.spills) {
      const q = Math.min(1, Math.max(0, (now - s.from) / s.time)), grow = q < .5 ? 2 * q * q : 1 - 2 * (1 - q) ** 2;
      const reach = Math.hypot(Math.max(s.px, w - s.px), Math.max(s.py, h - s.py)) * 1.22, r = reach * grow, wave = .13 * (1 - q * .6);
      x.fillStyle = s.color; x.beginPath();
      for (let k = 0; k <= 120; k++) {
        const a = k / 120 * Math.PI * 2, d = r * (1 + wave * (.55 * Math.sin(a * 3 + s.turn + q * 2) + .3 * Math.sin(a * 5 - s.turn * 2 - q * 3) + .15 * Math.sin(a * 9 + q * 6)));
        x.lineTo(s.px + Math.cos(a) * d, s.py + Math.sin(a) * d);
      }
      x.fill();
      for (const d of s.drops) { x.beginPath(); x.arc(s.px + Math.cos(d.a) * r * d.far, s.py + Math.sin(d.a) * r * d.far, Math.max(0, reach * d.size * Math.sin(Math.PI * Math.min(1, q * 1.15))), 0, 7); x.fill(); }
    }
  }
}
window.World = World;
