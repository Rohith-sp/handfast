// The handfast mascot: one ribbon that ties real knots. Plain WebGL 2, with a
// flat 2D drawing where that is missing. It only shows states that it is given;
// touching it moves the ribbon and nothing else.
{
const N = 200, M = 9, L = 8, HW = 0.2, DS = L / (N - 1), D = 12;
const clamp = (x, a = 0, b = 1) => Math.min(b, Math.max(a, x));
const smooth = (a, b, x) => { x = clamp((x - a) / (b - a)); return x * x * (3 - 2 * x); };
const mix = (a, b, t) => a + (b - a) * t;
const inOut = x => { x = clamp(x); return x < .5 ? 4 * x ** 3 : 1 - ((2 - 2 * x) ** 3) / 2; };
const out = x => 1 - (1 - clamp(x)) ** 4;
const buffer = () => ({ c: new Float32Array(N * 3), w: new Float32Array(N * 3), r: new Float32Array(N * M * 3) });
const copy = (to, from) => { to.c.set(from.c); to.w.set(from.w); to.r.set(from.r); };

// Which way the ribbon's width points along a line, kept free of sudden turns.
function frame(c, w, n, twist) {
  let px = 0, py = 1, pz = 0;
  for (let i = 0; i < n; i++) {
    const a = Math.max(0, i - 1) * 3, b = Math.min(n - 1, i + 1) * 3;
    let x = c[b] - c[a], y = c[b + 1] - c[a + 1], z = c[b + 2] - c[a + 2];
    const l = Math.hypot(x, y, z) || 1; x /= l; y /= l; z /= l;
    const flat = Math.hypot(x, y) || 1e-6;
    let d = px * x + py * y + pz * z;
    px -= d * x; py -= d * y; pz -= d * z;
    const rx = -y / flat, ry = x / flat, side = i === 0 || rx * px + ry * py >= 0 ? 1 : -1;
    const k = i === 0 ? 1 : 0.25 * flat;
    px = px * (1 - k) + rx * side * k; py = py * (1 - k) + ry * side * k; pz *= 1 - k;
    d = Math.hypot(px, py, pz) || 1; px /= d; py /= d; pz /= d;
    const q = twist ? twist((i / (n - 1) - .5) * L) : 0, cs = Math.cos(q), sn = Math.sin(q);
    w[i * 3] = px * cs + (y * pz - z * py) * sn;
    w[i * 3 + 1] = py * cs + (z * px - x * pz) * sn;
    w[i * 3 + 2] = pz * cs + (x * py - y * px) * sn;
  }
}

// A line from its heading at each place, so its length never changes.
function line(b, heading, depth, twist, cx = 0, cy = 0) {
  let x = 0, y = 0, mx = 0, my = 0;
  for (let i = 0; i < N; i++) {
    const s = (i / (N - 1) - .5) * L, h = heading(s);
    b.c[i * 3] = x; b.c[i * 3 + 1] = y; b.c[i * 3 + 2] = depth(s);
    mx += x / N; my += y / N;
    x += Math.cos(h) * DS; y += Math.sin(h) * DS;
  }
  for (let i = 0; i < N; i++) { b.c[i * 3] += cx - mx; b.c[i * 3 + 1] += cy - my; }
  frame(b.c, b.w, N, twist);
  b.r.fill(0);
}
const loop = (s, at, size) => Math.PI * (1 + Math.tanh((s - at) / size));

function idle(b, t) {
  const breath = Math.sin(t * .8);
  // A flourish: a large loop over a smaller one, never the ribbon of a charity.
  line(b, s => .35 + loop(s, -1.25, 1.12 + .05 * breath) - loop(s, 1.75, .84 - .03 * breath) + .12 * Math.sin(s * .8 + t * .3),
    s => -.45 * Math.tanh((s + 1.25) * 1.1) + .5 * Math.tanh((s - 1.75) * 1.3) + .08 * Math.sin(s * 1.6 - t * .7),
    s => .5 * Math.sin(s * .9 - t * .5) + Math.PI * smooth(-.4, 1, s), 0, .04 * breath);
}
function thinking(b, t) {
  const span = L + 4, at = k => ((t * 1.7 + k * span / 2) % span) - span / 2, one = at(0), two = at(1);
  line(b, s => loop(s, one, 1) - loop(s, two, 1.15) + .3 * Math.sin(s - t),
    s => [one, two].reduce((z, p, k) => z - (k ? -.5 : .5) * (s - p) * Math.exp(-(((s - p) / 1.5) ** 2)), 0),
    s => .8 * Math.sin(s * .8 - t * 1.6) + Math.PI * smooth(-1, 1, s), 0, 0);
}
const spots = [[.7, .5], [-.5, .75], [.2, -.45], [.95, -.1], [-.2, .2]];
const gestures = {
  shell: t => [.3 * Math.sin(t * 1.3), -.42 * Math.max(0, Math.sin(t * 12)) * smooth(-.5, .2, Math.sin(t * 2.1)), .2],
  files: t => [1.05 * Math.sin(t * 1.9), .75 * Math.abs(Math.cos(t * 1.9)) - .3, .1],
  browser: t => [.55 * Math.cos(t * 3.4), .55 * Math.sin(t * 3.4), .3 * Math.sin(t * 1.7)],
  desktop: t => {
    const k = Math.floor(t / .95), f = t / .95 - k, a = spots[k % 5], z = spots[(k + 1) % 5], e = inOut(f * 1.7);
    return [mix(a[0], z[0], e), mix(a[1], z[1], e), -.55 * Math.sin(Math.PI * smooth(.68, .95, f))];
  },
};
function acting(b, t, tool) {
  line(b, s => .25 + 1.75 * Math.sin(s * .82 + .5) + .12 * Math.sin(t * 2 - s),
    s => .4 * Math.sin(s * .9 + 1), s => .5 * Math.sin(s * 1.1 - t) + Math.PI * smooth(0, 1.6, s), -.15, -.3);
  const g = gestures[tool](t);
  for (let i = 0; i < N; i++) {
    const k = smooth(.42, 1, i / (N - 1)) ** 1.3;
    for (let a = 0; a < 3; a++) b.c[i * 3 + a] += g[a] * k;
  }
}
const failed = (b, t) => line(b, s => 1.55 * Math.sin(s * 2.1 + .4), s => .3 * Math.sin(s * 1.3),
  s => 1.05 * Math.sin(s * 1.2 + .06 * Math.sin(t * .5)), 0, -.85);
const stopped = b => line(b, s => 1.5 * Math.sin(s * 1.25 + 1.57), s => .2 * Math.sin(s), s => .5 * Math.sin(s * .7), 0, -.35);

// A long line with an overhand knot in its middle. The ribbon slides along it,
// so its end really goes through the loop.
const path = (() => {
  const S = .29, H = .17, END = 2.12, TAIL = 9.5, STEP = .02;
  const levels = [[-2.6, 0], [-1.932, 1], [-1.732, -1], [-.518, 1], [.518, -1], [1.732, 1], [1.932, -1], [2.6, 0]];
  const height = t => { let k = 0; while (t > levels[k + 1][0]) k++; const [a, p] = levels[k], [z, q] = levels[k + 1]; return mix(p, q, smooth(a, z, t)) * H; };
  const knot = [];
  for (let t = -END; t <= END; t += .003) knot.push([-(t ** 3 - 3 * t) * S, -(t ** 4 - 4 * t * t) * S, height(t)]);
  const tail = (p, q, turn, back) => {
    let h = Math.atan2(p[1] - q[1], p[0] - q[0]), [x, y, z] = p; const all = [];
    for (let s = STEP; s < TAIL; s += STEP) {
      h += turn * STEP * smooth(0, .9, s) / (.72 + s * .05);
      x += Math.cos(h) * STEP; y += Math.sin(h) * STEP;
      all.push([x, y, z - back * smooth(0, 1.4, s) - .035 * s]);
    }
    return all;
  };
  const e = knot.length - 1, before = tail(knot[0], knot[4], -1, .3).reverse(), after = tail(knot[e], knot[e - 4], 1, .05);
  const rough = [...before, ...knot, ...after], far = [0];
  for (let i = 1; i < rough.length; i++) far.push(far[i - 1] + Math.hypot(...rough[i].map((v, a) => v - rough[i - 1][a])));
  const start = far[before.length], end = far[before.length + e], n = Math.floor(far.at(-1) / STEP), c = new Float32Array(n * 3), w = new Float32Array(n * 3);
  for (let i = 0, k = 0; i < n; i++) {
    while (far[k + 1] < i * STEP) k++;
    const f = (i * STEP - far[k]) / (far[k + 1] - far[k] || 1);
    for (let a = 0; a < 3; a++) c[i * 3 + a] = mix(rough[k][a], rough[k + 1][a], f);
  }
  frame(c, w, n);
  return { c, w, n, STEP, first: Math.max(0, start - L - .05), last: (start + end) / 2 - L / 2 };
})();
function knotted(b, slide) {
  const from = mix(path.first, path.last, slide);
  for (let i = 0; i < N; i++) {
    const at = (from + i * DS) / path.STEP, k = clamp(Math.floor(at), 0, path.n - 2), f = at - k;
    for (let a = 0; a < 3; a++) {
      b.c[i * 3 + a] = mix(path.c[k * 3 + a], path.c[k * 3 + 3 + a], f) + (a === 1 ? .1 : 0);
      b.w[i * 3 + a] = mix(path.w[k * 3 + a], path.w[k * 3 + 3 + a], f);
    }
  }
  b.r.fill(0);
}

// The same knot pulled flat. A flat strip then folds into a regular pentagon.
// Each point is reflected at the sides where the strip is folded.
const deg = Math.PI / 180, R = 2 * HW / (2 * Math.tan(36 * deg) * Math.sin(72 * deg));
const mid = k => { const a = (-90 + 72 * (k + 1)) * deg; return [Math.cos(a), Math.sin(a)]; };
const creases = [mid(2), mid(4), mid(1)], order = [1, 3, 0, 2], M0 = mid(0).map(v => v * R), M3 = mid(3).map(v => v * R);
const seg = 2 * R * Math.sin(72 * deg), enter = (L - 4 * seg) / 2;
const d0 = [(creases[0][0] * R - M0[0]) / seg, (creases[0][1] * R - M0[1]) / seg];
function folded(b, t) {
  const cy = .42, S = [0, 0, 0];
  const place = (s, v) => {
    const q0 = enter - s, q1 = s - enter - 4 * seg, lead = .22, bend = 1.75;
    if (q0 > lead || q1 > lead) {
      const first = q0 > lead, q = (first ? q0 : q1) - lead, m = first ? 1 : -1;
      const base = first ? M0 : M3, dx = first ? -d0[0] : -M0dir[0], dy = -d0[1];
      const h0 = Math.atan2(dy, dx), h = h0 + m * bend * q, k = m * bend;
      const x = base[0] + dx * lead + (Math.sin(h) - Math.sin(h0)) / k, y = base[1] + dy * lead - (Math.cos(h) - Math.cos(h0)) / k;
      const roll = smooth(0, 1.2, q) * (.6 * Math.sin(1.7 * q - t * .7) + .15), nx = Math.sin(h), ny = -Math.cos(h);
      S[0] = x + nx * v * Math.cos(roll); S[1] = y + ny * v * Math.cos(roll);
      S[2] = ((first ? order[0] : order[3]) - 1.5) * .05 + v * Math.sin(roll) + smooth(0, 1.4, q) * .16 * Math.sin(1.7 * q - t * .7 + 1);
    } else {
      let x = M0[0] + d0[0] * (s - enter) - d0[1] * v, y = M0[1] + d0[1] * (s - enter) + d0[0] * v, z = order[0];
      for (let k = 0; k < 3; k++) {
        const [a, c] = creases[k], h = x * a + y * c - R;
        if (h < -.07) break;
        const back = h + Math.sqrt(h * h + 1e-4);
        x -= a * back; y -= c * back; z = mix(order[k], order[k + 1], smooth(-.05, .05, h));
        if (h < 0) break;
      }
      S[0] = x; S[1] = y; S[2] = (z - 1.5) * .05;
    }
    S[1] += cy;
  };
  for (let i = 0; i < N; i++) {
    const s = i * DS;
    place(s, HW); const top = S.slice(); place(s, -HW);
    let w = top.map((v, a) => v - S[a]); const l = Math.hypot(...w) || 1; w = w.map(v => v / l);
    place(s, 0); const c = S.slice();
    for (let a = 0; a < 3; a++) { b.c[i * 3 + a] = c[a]; b.w[i * 3 + a] = w[a]; }
    for (let j = 0; j < M; j++) {
      const v = (j * 2 / (M - 1) - 1) * HW; place(s, v);
      for (let a = 0; a < 3; a++) b.r[(i * M + j) * 3 + a] = S[a] - c[a] - v * w[a];
    }
  }
}
const M0dir = [d0[0] * -1, d0[1]];

// Goes from one shape to another, a different amount at each place.
function blend(to, a, b, amount) {
  for (let i = 0; i < N; i++) {
    const e = amount(i / (N - 1)), o = i * 3;
    for (let k = o; k < o + 3; k++) { to.c[k] = mix(a.c[k], b.c[k], e); }
    const dot = a.w[o] * b.w[o] + a.w[o + 1] * b.w[o + 1] + a.w[o + 2] * b.w[o + 2];
    // Half a turn needs a way around, or the ribbon would become a thread.
    const around = dot < 0 ? Math.sin(Math.PI * e) * -dot : 0;
    let x = mix(a.w[o], b.w[o], e), y = mix(a.w[o + 1], b.w[o + 1], e), z = mix(a.w[o + 2], b.w[o + 2], e) + around;
    const l = Math.hypot(x, y, z) || 1;
    to.w[o] = x / l; to.w[o + 1] = y / l; to.w[o + 2] = z / l;
    for (let k = i * M * 3; k < (i + 1) * M * 3; k++) to.r[k] = mix(a.r[k], b.r[k], e);
  }
}
const surface = (b, d, s) => {
  for (let i = 0; i < N; i++) for (let j = 0; j < M; j++) for (let a = 0; a < 3; a++)
    s[(i * M + j) * 3 + a] = b.c[i * 3 + a] + (d ? d[i * 3 + a] : 0) + b.w[i * 3 + a] * (j * 2 / (M - 1) - 1) * HW + b.r[(i * M + j) * 3 + a];
};

const hex = h => [1, 3, 5].map(k => (parseInt(h.slice(k, k + 2), 16) / 255) ** 2.2);
const css = c => `rgb(${c.map(v => Math.round(clamp(v) ** (1 / 2.2) * 255))})`;
const PEARL = hex('#efe8dc');

function flat(ctx, s, project, front, back) {
  const quads = [];
  for (let i = 0; i < N - 1; i++) for (let g = 0; g < M - 1; g++) {
    const p = [[i, g], [i + 1, g], [i + 1, g + 1], [i, g + 1]].map(([k, j]) => (k * M + j) * 3);
    const pts = p.map(o => project(s[o], s[o + 1], s[o + 2]));
    const e = p.map(o => [s[o], s[o + 1], s[o + 2]]), u = e[1].map((v, a) => v - e[0][a]), v = e[3].map((q, a) => q - e[0][a]);
    const n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]], l = Math.hypot(...n) || 1;
    quads.push({ pts, z: e.reduce((a, q) => a + q[2], 0), n: n[2] / l });
  }
  quads.sort((a, b) => a.z - b.z);
  for (const q of quads) {
    ctx.fillStyle = ctx.strokeStyle = css((q.n > 0 ? front : back).map(v => v * (.35 + .65 * Math.abs(q.n))));
    ctx.beginPath(); q.pts.forEach((p, k) => k ? ctx.lineTo(...p) : ctx.moveTo(...p)); ctx.closePath(); ctx.fill(); ctx.stroke();
  }
}

const VS = `#version 300 es
layout(location=0) in vec3 p; layout(location=1) in vec3 n; layout(location=2) in vec3 t; layout(location=3) in vec2 uv;
uniform mat3 R; uniform mat4 P, S; out vec3 q, nn, tt; out vec4 sh; out vec2 st;
void main(){ q=R*p; nn=R*n; tt=R*t; st=uv; sh=S*vec4(q,1.); gl_Position=P*vec4(q,1.); }`;
const FS = `#version 300 es
precision highp float; precision highp sampler2DShadow;
in vec3 q, nn, tt; in vec4 sh; in vec2 st; out vec4 o;
uniform vec3 A, B; uniform float shadows, dim; uniform sampler2DShadow map;
float hash(float x){ return fract(sin(x*91.7)*4375.5); }
void main(){
  float end=min(st.x,8.-st.x); if(end<.17*(1.-abs(st.y))) discard;
  float side=gl_FrontFacing?1.:-1.; vec3 N=normalize(nn)*side, T=normalize(tt), V=normalize(vec3(0.,0.,12.)-q);
  vec3 K=normalize(vec3(-.45,.75,.6)), F=normalize(vec3(.8,-.1,.5)), H=normalize(K+V), G=normalize(F+V);
  vec3 base=gl_FrontFacing?A:B;
  float lit=1.;
  if(shadows>.5){ lit=0.; vec3 c=sh.xyz*.5+.5; for(int x=-1;x<=1;x++)for(int y=-1;y<=1;y++) lit+=texture(map,vec3(c.xy+vec2(x,y)*.0016,c.z-.0035)); lit/=9.; }
  float thread=.86+.14*hash(floor(st.y*46.)); vec3 W=normalize(cross(N,T));
  float kd=dot(N,K), wrap=clamp((kd+.35)/1.35,0.,1.);
  float a=dot(T,H), satin=pow(max(0.,1.-a*a),38.)*smoothstep(-.1,.5,kd), b=dot(T,G), soft=pow(max(0.,1.-b*b),16.)*.35;
  float rim=pow(1.-clamp(dot(N,V),0.,1.),3.);
  vec3 c=base*(.07+.95*wrap*mix(.22,1.,lit));
  c+=base*max(0.,-kd)*.12;
  c+=mix(base,vec3(1.),.45)*(satin*thread*.75*lit+soft*thread*.45)+base*rim*.5;
  c*=1.-.28*smoothstep(.84,.87,abs(st.y))*(1.-smoothstep(.93,.96,abs(st.y)));
  c=mix(c,vec3(dot(c,vec3(.3,.6,.1))),dim);
  c=c*(1.+c*.12)/(1.+c*.55);
  o=vec4(pow(c,vec3(1./2.2)),1.);
}`;
const SV = `#version 300 es
layout(location=0) in vec3 p; uniform mat3 R; uniform mat4 S; void main(){ gl_Position=S*vec4(R*p,1.); }`;
const SF = `#version 300 es
precision lowp float; void main(){}`;

class Ribbon {
  constructor(canvas, { box, color = '#19b5f1', still = false, onQuality } = {}) {
    Object.assign(this, { canvas, box: box || canvas, still, onQuality, name: 'idle', tool: 'files', t: 0, age: 9, slide: 0, tight: 0, lively: 1 });
    this.color = hex(color); this.back = this.color.slice(); this.front = PEARL.slice(); this.dim = 0;
    this.now = buffer(); this.from = buffer(); this.to = buffer(); this.tmp = buffer();
    this.d = new Float32Array(N * 3); this.v = new Float32Array(N * 3); this.s = new Float32Array(N * M * 3);
    this.nrm = new Float32Array(N * M * 3); this.tan = new Float32Array(N * M * 3);
    this.look = [0, 0]; this.lean = [0, 0]; this.zoom = 1; this.mouse = null; this.held = null; this.quality = 0; this.slow = 0; this.frames = 0;
    idle(this.now, 0); copy(this.from, this.now);
    try { this.setup(); } catch (error) { console.warn(error); this.gl = null; }
    if (!this.gl) { this.ctx = canvas.getContext('2d'); this.quality = 3; }
    this.play(); this.visible = true;
    new IntersectionObserver(([e]) => { this.visible = e.isIntersecting; this.wake(); }).observe(canvas);
    new ResizeObserver(() => { this.dirty = true; this.wake(); }).observe(canvas);
    document.addEventListener('visibilitychange', () => this.wake());
    this.wake();
  }
  setup() {
    const gl = this.canvas.getContext('webgl2', { antialias: true, alpha: true, powerPreference: 'low-power' });
    if (!gl) return;
    const program = (v, f) => {
      const p = gl.createProgram();
      for (const [kind, text] of [[gl.VERTEX_SHADER, v], [gl.FRAGMENT_SHADER, f]]) {
        const s = gl.createShader(kind); gl.shaderSource(s, text); gl.compileShader(s);
        if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw Error(gl.getShaderInfoLog(s));
        gl.attachShader(p, s);
      }
      gl.linkProgram(p); if (!gl.getProgramParameter(p, gl.LINK_STATUS)) throw Error(gl.getProgramInfoLog(p));
      const u = {}; for (let k = gl.getProgramParameter(p, gl.ACTIVE_UNIFORMS); k--;) { const { name } = gl.getActiveUniform(p, k); u[name] = gl.getUniformLocation(p, name); }
      return { p, u };
    };
    this.main = program(VS, FS); this.cast = program(SV, SF);
    const uv = new Float32Array(N * M * 2), index = new Uint16Array((N - 1) * (M - 1) * 6);
    for (let i = 0; i < N; i++) for (let j = 0; j < M; j++) uv.set([i * DS, j * 2 / (M - 1) - 1], (i * M + j) * 2);
    let k = 0;
    for (let i = 0; i < N - 1; i++) for (let j = 0; j < M - 1; j++) { const a = i * M + j; index.set([a, a + M, a + 1, a + 1, a + M, a + M + 1], k); k += 6; }
    this.count = k; this.vao = gl.createVertexArray(); gl.bindVertexArray(this.vao);
    this.buffers = [this.s, this.nrm, this.tan, uv].map((data, at) => {
      const b = gl.createBuffer(); gl.bindBuffer(gl.ARRAY_BUFFER, b); gl.bufferData(gl.ARRAY_BUFFER, data, at < 3 ? gl.DYNAMIC_DRAW : gl.STATIC_DRAW);
      gl.enableVertexAttribArray(at); gl.vertexAttribPointer(at, at < 3 ? 3 : 2, gl.FLOAT, false, 0, 0); return b;
    });
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, gl.createBuffer()); gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, index, gl.STATIC_DRAW);
    const map = gl.createTexture(); gl.bindTexture(gl.TEXTURE_2D, map); gl.texStorage2D(gl.TEXTURE_2D, 1, gl.DEPTH_COMPONENT24, 1024, 1024);
    for (const [a, b] of [['MIN_FILTER', 'LINEAR'], ['MAG_FILTER', 'LINEAR'], ['WRAP_S', 'CLAMP_TO_EDGE'], ['WRAP_T', 'CLAMP_TO_EDGE'], ['COMPARE_MODE', 'COMPARE_REF_TO_TEXTURE'], ['COMPARE_FUNC', 'LEQUAL']]) gl.texParameteri(gl.TEXTURE_2D, gl['TEXTURE_' + a], gl[b]);
    this.fbo = gl.createFramebuffer(); gl.bindFramebuffer(gl.FRAMEBUFFER, this.fbo);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.TEXTURE_2D, map, 0); gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.enable(gl.DEPTH_TEST);
    this.canvas.addEventListener('webglcontextlost', e => { e.preventDefault(); this.lost = true; });
    this.canvas.addEventListener('webglcontextrestored', () => { this.setup(); this.lost = false; this.dirty = true; this.wake(); });
    // Light from the upper left, looking at the middle.
    const z = [-.45, .75, .6].map(v => v / Math.hypot(.45, .75, .6)), x = [z[2], 0, -z[0]].map(v => v / Math.hypot(z[2], z[0]));
    const y = [z[1] * x[2], z[2] * x[0] - z[0] * x[2], -z[1] * x[0]], r = 1 / 4.3;
    this.light = new Float32Array([x[0] * r, y[0] * r, -z[0] * r, 0, x[1] * r, y[1] * r, -z[1] * r, 0, x[2] * r, y[2] * r, -z[2] * r, 0, 0, 0, 0, 1]);
    this.gl = gl;
  }

  // ---- What it shows
  set(name, tool) {
    if (tool) this.tool = tool;
    if (name === this.name && !tool) return;
    if (name === this.name) return this.wake();
    const was = this.name;
    copy(this.from, this.now); this.name = name; this.age = 0;
    this.unties = name === 'failed' && this.slide > .5;
    if (!this.knots() && !this.unties) this.slide = 0;
    this.begin = this.slide; this.tight = 0;
    if (name === 'approval' || name === 'stopped') { this.held = null; this.v.fill(0); if (name === 'stopped') this.d.fill(0); }
    if (name === 'failed' && was !== 'idle') for (let i = 0; i < N; i++) this.v[i * 3 + 1] += 2.2 * Math.sin(i * .3);
    this.dirty = true; this.wake();
  }
  knots() { return this.name === 'approval' || this.name === 'done' || this.name === 'unchecked'; }
  setColor(h) { this.color = hex(h); this.dirty = true; this.wake(); }

  shape(dt) {
    const { name, t } = this; this.age += dt;
    if (name !== 'stopped' && name !== 'approval') this.t += dt * (.55 + .45 * this.lively);
    let start = .42;
    if (this.knots()) {
      const wait = this.begin > .5 ? 0 : .3, length = this.begin > .5 ? .01 : .95;
      this.slide = this.still ? 1 : mix(this.begin, 1, inOut((this.age - wait) / length));
      knotted(this.to, this.slide);
      if (name !== 'approval') {
        this.tight = this.still ? 1 : out((this.age - wait - length * .93) / .42);
        if (this.tight > 0) {
          folded(this.tmp, t);
          const open = name === 'unchecked' ? u => 1 - .8 * smooth(.6, .82, u) : () => 1;
          const loose = this.loose ||= buffer(); copy(loose, this.to);
          blend(this.to, loose, this.tmp, u => this.tight * open(u));
        }
      }
    } else if (this.unties && this.age < .75) {
      this.slide = 1 - inOut(this.age / .75); knotted(this.to, this.slide);
      if (this.age + dt >= .75) { this.unties = false; this.age = 0; this.slide = 0; copy(this.from, this.to); copy(this.now, this.to); return; }
      start = .16;
    } else ({ idle, thinking, failed, stopped, acting: (b, q) => acting(b, q, this.tool) })[name](this.to, t);
    if (name === 'stopped') start = .1;
    if (this.still || this.age > start + .3) return void copy(this.now, this.to);
    blend(this.now, this.from, this.to, u => inOut((this.age - (name === 'stopped' ? 0 : .2) * u) / start));
  }

  // The ribbon gives way like a string: a pull runs along it as a wave.
  physics(dt) {
    const { d, v, held, now } = this, calm = this.name === 'approval' || this.name === 'stopped';
    if (this.still) return void d.fill(0);
    const steps = Math.min(40, Math.ceil(dt * 960)), h = dt / steps, k = calm ? 260 : 70 / (.4 + .6 * this.lively), drag = Math.exp(-h * (calm ? 26 : 5.5 - 2.6 * this.lively));
    const wish = calm || !this.mouse || this.name !== 'idle' ? 0 : 5 * this.lively;
    for (let q = 0; q < steps; q++) {
      for (let i = 0; i < N; i++) for (let a = 0; a < 3; a++) {
        const o = i * 3 + a, l = i ? d[o - 3] : d[o], r = i < N - 1 ? d[o + 3] : d[o];
        let f = 160000 * (l + r - 2 * d[o]) - k * d[o];
        if (wish && a < 2) f += wish * (this.mouse[a] - now.c[o]) * smooth(.8, 1, i / (N - 1));
        if (held) { const near = Math.exp(-(((i - held.i) / 7) ** 2)); if (near > .02) f += near * (2600 * ((a < 2 ? held.to[a] : now.c[held.i * 3 + 2] + .5) - now.c[held.i * 3 + a] - d[held.i * 3 + a]) - 40 * v[o]); }
        v[o] = (v[o] + f * h) * drag;
      }
      for (let o = 0; o < N * 3; o++) d[o] = clamp(d[o] + v[o] * h, -4, 4);
    }
  }

  // ---- Play. None of this tells the page anything.
  play() {
    const c = this.canvas, spot = e => {
      const r = c.getBoundingClientRect(), x = e.clientX - r.left, y = e.clientY - r.top;
      return { x, y, w: [(x - this.cx) / this.unit, (this.cy - y) / this.unit] };
    };
    const near = p => {
      let best = 1e9, at = 0;
      for (let i = 0; i < N; i++) {
        const k = D / (D - this.now.c[i * 3 + 2]), q = Math.hypot(this.now.c[i * 3] + this.d[i * 3] - p.w[0] / k, this.now.c[i * 3 + 1] + this.d[i * 3 + 1] - p.w[1] / k);
        if (q < best) { best = q; at = i; }
      }
      return [at, best];
    };
    const free = () => !this.still && this.name !== 'approval' && this.name !== 'stopped';
    c.addEventListener('pointerdown', e => {
      const p = spot(e), [i, far] = near(p);
      if (!free() || far > .34) return;
      this.held = { i, to: p.w }; c.setPointerCapture(e.pointerId); e.preventDefault(); this.wake();
    });
    addEventListener('pointermove', e => {
      const p = spot(e), was = this.last, time = e.timeStamp; this.last = { ...p, time };
      if (e.pointerType !== 'touch' || this.held) { this.mouse = p.w; this.look = [clamp(p.w[0] / 5, -1, 1), clamp(p.w[1] / 4, -1, 1)]; }
      if (this.held) this.held.to = p.w;
      else if (free() && was && e.pointerType !== 'touch') {
        const [i, far] = near(p), s = Math.max(8, time - was.time) / 1000, x = clamp((p.w[0] - was.w[0]) / s, -14, 14), y = clamp((p.w[1] - was.w[1]) / s, -14, 14);
        c.style.cursor = far < .3 ? 'grab' : '';
        if (far < .24 && Math.hypot(x, y) > 1.5) for (let k = 0; k < N; k++) { const g = .16 * this.lively * Math.exp(-(((k - i) / 6) ** 2)); this.v[k * 3] += x * g; this.v[k * 3 + 1] += y * g; }
      }
      if (!free()) c.style.cursor = '';
      this.touched = performance.now(); this.wake();
    }, { passive: true });
    for (const kind of ['pointerup', 'pointercancel']) addEventListener(kind, () => { this.held = null; });
    // A page can still be scrolled with a finger next to the ribbon.
    c.addEventListener('touchstart', e => { if (this.held) e.preventDefault(); }, { passive: false });
    document.documentElement.addEventListener('pointerleave', () => { this.mouse = null; this.look = [0, 0]; });
  }

  // ---- Drawing
  wake() {
    if (this.running || !this.visible || document.hidden || this.lost) return;
    this.running = true; this.time = performance.now(); requestAnimationFrame(t => this.tick(t));
  }
  tick(time) {
    const resting = this.name === 'idle' && this.age > 3 && performance.now() - (this.touched || 0) > 2500 && !this.held;
    if (resting && time - this.time < 38) return void requestAnimationFrame(t => this.tick(t));
    const gap = time - this.time, dt = clamp(gap / 1000, .001, .05); this.time = time;
    if (!this.visible || document.hidden || this.lost) { this.running = false; return; }
    this.advance(this.still ? .001 : dt); this.draw();
    if (this.still) { this.running = false; return; }
    if (!resting && this.gl) this.adapt(gap);
    requestAnimationFrame(t => this.tick(t));
  }
  // Fewer pixels first, then no shadows. The page around it stays as it is.
  adapt(gap) {
    if (gap > 100) return;
    this.slow = mix(this.slow || gap, gap, .04);
    if (++this.frames > 90 && this.slow > 21 && this.quality < 2) { this.quality++; this.frames = 0; this.slow = 0; this.dirty = true; this.onQuality?.(this.quality); }
  }
  advance(dt) {
    this.shape(dt); this.physics(dt);
    const state = { approval: '#ff9a00', failed: '#ef2b23' }[this.name], k = this.still ? 1 : 1 - Math.exp(-dt * 9), back = state ? hex(state) : this.color;
    const tint = this.name === 'approval' || this.name === 'failed' ? .88 : 0;
    for (let a = 0; a < 3; a++) { this.back[a] = mix(this.back[a], back[a], k); this.front[a] = mix(this.front[a], mix(PEARL[a], back[a], tint), k); }
    this.dim = mix(this.dim, this.name === 'stopped' ? .85 : 0, this.name === 'stopped' ? 1 : k);
    // Comes closer to a finished knot, and gives a long line more room.
    const knot = this.knots() || this.unties, zoom = knot ? mix(.74, 1.18, this.slide) * (1 + .12 * this.tight) : this.name === 'acting' ? .9 : 1;
    this.zoom = mix(this.zoom, zoom, this.still ? 1 : 1 - Math.exp(-dt * 6));
    const quiet = this.still || this.name === 'approval' || this.name === 'stopped';
    for (let a = 0; a < 2; a++) this.lean[a] = mix(this.lean[a], quiet ? 0 : this.look[a], 1 - Math.exp(-dt * 3));
  }
  draw() {
    const { canvas, s, nrm, tan, gl } = this, r = canvas.getBoundingClientRect(), b = this.box.getBoundingClientRect();
    const scale = Math.min(devicePixelRatio || 1, 2) * [1, .68, .68, 1][this.quality], w = Math.max(1, Math.round(r.width * scale)), h = Math.max(1, Math.round(r.height * scale));
    if (canvas.width !== w || canvas.height !== h) { canvas.width = w; canvas.height = h; }
    this.unit = Math.min(b.width / 5, b.height / 3.7) * this.zoom; this.cx = b.left - r.left + b.width / 2; this.cy = b.top - r.top + b.height / 2;
    surface(this.now, this.d, s);
    if (!gl) {
      const x = this.ctx; x.clearRect(0, 0, w, h);
      return flat(x, s, (a, c, z) => { const k = D / (D - z) * this.unit * scale; return [this.cx * scale + a * k, this.cy * scale - c * k]; }, this.front, this.back);
    }
    for (let i = 0; i < N; i++) for (let j = 0; j < M; j++) {
      const o = (i * M + j) * 3, a = (Math.max(0, i - 1) * M + j) * 3, z = (Math.min(N - 1, i + 1) * M + j) * 3, c = (i * M + Math.max(0, j - 1)) * 3, e = (i * M + Math.min(M - 1, j + 1)) * 3;
      const x1 = s[z] - s[a], y1 = s[z + 1] - s[a + 1], z1 = s[z + 2] - s[a + 2], x2 = s[e] - s[c], y2 = s[e + 1] - s[c + 1], z2 = s[e + 2] - s[c + 2];
      const x = y1 * z2 - z1 * y2, y = z1 * x2 - x1 * z2, q = x1 * y2 - y1 * x2, l = Math.hypot(x, y, q) || 1, m = Math.hypot(x1, y1, z1) || 1;
      nrm[o] = x / l; nrm[o + 1] = y / l; nrm[o + 2] = q / l; tan[o] = x1 / m; tan[o + 1] = y1 / m; tan[o + 2] = z1 / m;
    }
    [s, nrm, tan].forEach((data, k) => { gl.bindBuffer(gl.ARRAY_BUFFER, this.buffers[k]); gl.bufferSubData(gl.ARRAY_BUFFER, 0, data); });
    const yaw = this.lean[0] * .32, pitch = -this.lean[1] * .24, cy = Math.cos(yaw), sy = Math.sin(yaw), cp = Math.cos(pitch), sp = Math.sin(pitch);
    const turn = new Float32Array([cy, sp * sy, -cp * sy, 0, cp, sp, sy, -sp * cy, cp * cy]);
    const near = 7, far = 17, ox = 2 * this.cx / r.width - 1, oy = 1 - 2 * this.cy / r.height, p = (far + near) / (far - near);
    // Divides by the distance to the viewer, with the box in the middle.
    const view = new Float32Array([2 * this.unit * D / r.width, 0, 0, 0, 0, 2 * this.unit * D / r.height, 0, 0, -ox, -oy, -p, -1, ox * D, oy * D, p * D - 2 * far * near / (far - near), D]);
    const shadows = this.quality < 2;
    gl.bindVertexArray(this.vao);
    if (shadows) {
      gl.bindFramebuffer(gl.FRAMEBUFFER, this.fbo); gl.viewport(0, 0, 1024, 1024); gl.clear(gl.DEPTH_BUFFER_BIT); gl.useProgram(this.cast.p);
      gl.uniformMatrix3fv(this.cast.u.R, false, turn); gl.uniformMatrix4fv(this.cast.u.S, false, this.light);
      gl.drawElements(gl.TRIANGLES, this.count, gl.UNSIGNED_SHORT, 0); gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    }
    gl.viewport(0, 0, w, h); gl.clearColor(0, 0, 0, 0); gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT); gl.useProgram(this.main.p);
    const { u } = this.main;
    gl.uniformMatrix3fv(u.R, false, turn); gl.uniformMatrix4fv(u.P, false, view); gl.uniformMatrix4fv(u.S, false, this.light);
    gl.uniform3fv(u.A, this.front); gl.uniform3fv(u.B, this.back); gl.uniform1f(u.shadows, shadows ? 1 : 0); gl.uniform1f(u.dim, this.dim);
    gl.drawElements(gl.TRIANGLES, this.count, gl.UNSIGNED_SHORT, 0);
  }
}

// The finished knot as a flat mark, for logos: the top layer of the folded strip
// covers the pentagon except for one corner, where the front shows.
Ribbon.mark = (canvas, color = '#19b5f1', front = '#efe8dc') => {
  const x = canvas.getContext('2d'), { width: w, height: h } = canvas;
  const corner = k => [w / 2 + w * .48 * Math.cos((18 + 72 * k) * deg), h * .53 - w * .48 * Math.sin((18 + 72 * k) * deg)];
  const fill = (corners, paint) => { x.fillStyle = paint; x.beginPath(); corners.forEach(k => x.lineTo(...corner(k))); x.fill(); };
  x.clearRect(0, 0, w, h); fill([0, 1, 2, 3, 4], front); fill([1, 2, 3, 4], color);
};
window.Ribbon = Ribbon;
}
