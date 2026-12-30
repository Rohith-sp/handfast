// The handfast mascot: a drop of black ink with eyes and two free hands. It
// turns into what handfast is doing. Drawn with one WebGL 2 shader, or as a
// flat face where that is missing. It only shows states that it is given;
// touching it moves it and nothing else.
{
const clamp = (x, a = 0, b = 1) => Math.min(b, Math.max(a, x));
const mix = (a, b, t) => a + (b - a) * t;
const hex = h => [1, 3, 5].map(k => (parseInt(h.slice(k, k + 2), 16) / 255) ** 2.2);
const css = c => `rgb(${c.map(v => Math.round(clamp(v) ** (1 / 2.2) * 255))})`;
const S = Math.sin, C = Math.cos;

// form: 0 itself, 1 terminal, 2 papers, 3 globe, 4 pointer, 5 puddle, 6 resting
// eyes: 0 open, 1 happy, 2 crossed out, 3 closed, 4 prompt, 5 wide, 6 doubtful
// Each hand is x, y, z and its pose: 0 closed, 1 open, 2 thumb up.
const states = {
  idle: { form: 0, eyes: 0, hands: t => [-1.3, -.42 + .07 * S(t * 1.6), .3, 0, 1.3, -.42 + .07 * S(t * 1.6 + 1), .3, 0] },
  thinking: { form: 0, eyes: 0, drops: 1, look: [.35, .75], hands: t => [-1.15, -.62, .5, 0, .5, -.78 + .04 * S(t * 5), 1.02, 0] },
  shell: { form: 1, eyes: 4, hands: t => [-.55, -1.02 + .16 * Math.max(0, S(t * 13)), .75, 0, .55, -1.02 + .16 * Math.max(0, S(t * 13 + 2.4)), .75, 0] },
  files: { form: 2, eyes: 0, hands: t => [-1.05, -.15 + .3 * S(t * 2.6), .45, .5, 1.05 + .28 * Math.max(0, C(t * 2.6)), .1 - .45 * S(t * 2.6), .45, .5] },
  browser: { form: 3, eyes: 0, hands: t => [1.42 * C(t * 1.8), .5 * S(t * 1.8), .95 * S(t * 1.8), 0, -1.42 * C(t * 1.8), -.5 * S(t * 1.8), -.95 * S(t * 1.8), 0] },
  desktop: { form: 4, eyes: 0, hands: t => [-1.2, -.7, .3, 0, 1.2, -.75 + .05 * S(t * 3), .3, 0] },
  approval: { form: 0, eyes: 5, color: '#ff9a00', calm: true, look: [0, 0], hands: () => [-1.22, -.5, .35, 0, 1.2, .5, .7, 1] },
  done: { form: 0, eyes: 1, hands: t => [-1.25, -.45 + .05 * S(t * 2), .35, 0, 1.24, .28 + .06 * S(t * 2), .65, 2] },
  unchecked: { form: 0, eyes: 6, look: [.3, .1], hands: t => [-1.2, -.55, .35, 0, .72, -.72 + .03 * S(t * 2), 1, 0] },
  failed: { form: 5, eyes: 2, color: '#f0352b', look: [0, 0], hands: () => [-1.45, -.93, .5, .8, 1.43, -.95, .5, .8] },
  stopped: { form: 6, eyes: 3, grey: true, calm: true, look: [0, 0], hands: () => [-1.22, -.86, .4, 0, 1.22, -.86, .4, 0] },
};

const VS = `#version 300 es
void main(){ vec2 p=vec2(gl_VertexID==1?3.:-1.,gl_VertexID==2?3.:-1.); gl_Position=vec4(p,0.,1.); }`;
const FS = `#version 300 es
precision highp float; out vec4 o;
uniform vec3 view, acc; uniform float ring, spin, t, kind, fa, fb, m, ea, eb, em, blink, drops, grey, hop, tall;
uniform vec2 look, lean; uniform float roll; uniform vec3 pull; uniform vec4 hl, hr;
float smin(float a,float b,float k){ float h=max(k-abs(a-b),0.)/k; return min(a,b)-h*h*k*.25; }
float cap(vec3 p,vec3 a,vec3 b,float r){ vec3 q=p-a,d=b-a; return length(q-d*clamp(dot(q,d)/dot(d,d),0.,1.))-r; }
float ell(vec3 p,vec3 r){ float a=length(p/r), b=length(p/(r*r)); return a*(a-1.)/max(b,1e-4); }
float box(vec3 p,vec3 b,float r){ vec3 q=abs(p)-b+r; return length(max(q,0.))+min(max(q.x,max(q.y,q.z)),0.)-r; }
mat2 rot(float a){ float c=cos(a),s=sin(a); return mat2(c,s,-s,c); }
float arrow(vec2 p){ vec2 v[7]=vec2[7](vec2(-.62,.95),vec2(-.62,-.72),vec2(-.2,-.34),vec2(.1,-1.),vec2(.4,-.86),vec2(.12,-.22),vec2(.66,-.18));
  float d=dot(p-v[0],p-v[0]),s=1.; for(int i=0,j=6;i<7;j=i,i++){ vec2 e=v[j]-v[i],w=p-v[i],b=w-e*clamp(dot(w,e)/dot(e,e),0.,1.); d=min(d,dot(b,b));
  bvec3 c=bvec3(p.y>=v[i].y,p.y<v[j].y,e.x*w.y>e.y*w.x); if(all(c)||all(not(c))) s=-s; } return s*sqrt(d); }
float self(vec3 p){
  float d=ell(p-vec3(0.,-.06,0.),vec3(.98,.9,.86));
  if(kind<.5){ // A tip that bends over, like ink that has just landed.
    d=smin(d,cap(p,vec3(-.12,.6,0.),vec3(.08,1.02,0.),.24),.42); d=smin(d,cap(p,vec3(.08,1.02,0.),vec3(.42,1.2,0.),.1),.22);
  } else if(kind<1.5){ vec3 q=vec3(abs(p.x),p.yz);
    vec2 e=vec2(q.x-.5,q.y-.62)*rot(-.24); float w=max(abs(e.x)*.9+(e.y-.62)*.42,-e.y-.3); vec2 g=vec2(w,abs(q.z)-.1); d=smin(d,(min(max(g.x,g.y),0.)+length(max(g,0.))-.05)*.8,.16);
  } else { d=box(p-vec3(0.,-.06,0.),vec3(1.02,.82,.72),.5); vec3 q=vec3(abs(p.x),p.yz);
    d=smin(d,cap(q,vec3(.42,.7,0.),vec3(.52,1.08,0.),.055),.12); d=min(d,length(q-vec3(.53,1.14,0.))-.13); }
  return d; }
float form(float id,vec3 p){
  if(id<.5) return self(p);
  if(id<1.5) return box(p,vec3(1.2,.84,.2),.17);
  if(id<2.5){ float d=1e3; for(int i=0;i<3;i++){ float k=float(i)-1.; vec3 q=p-vec3(k*.13,k*-.05,k*.27+.1); q.xy*=rot(k*-.13+.05*sin(t*2.6+k)); d=min(d,box(q,vec3(.76,.98,.07),.065)); } return d; }
  if(id<3.5){ vec3 q=p; q.yz*=rot(.38); q.xy*=rot(-.28); return min(length(p)-.86,length(vec2(length(q.xz)-1.34,q.y))-.05); }
  if(id<4.5){ vec3 q=p; q.xy*=rot(.1); float a=arrow(q.xy); vec2 w=vec2(a,abs(q.z)-.14); return min(max(w.x,w.y),0.)+length(max(w,0.))-.13; }
  if(id<5.5) return smin(ell(p-vec3(0.,-.86,0.),vec3(1.5,.3,.8)),ell(p-vec3(-.1,-.62,.1),vec3(.72,.42,.5)),.35);
  return ell(p-vec3(0.,-.42,0.),vec3(1.12,.66,.88)); }
float hand(vec3 p,vec4 h,float side){
  p-=h.xyz; p.x*=side; float open=h.w<1.?h.w:max(0.,2.-h.w), up=max(0.,h.w-1.);
  float d=ell(p,vec3(.2+.05*up,.2+.03*open-.02*up,.17-.05*open));
  if(open>.02) for(int i=0;i<3;i++){ float k=float(i)-1.; d=smin(d,cap(p,vec3(k*.11,.1,0.),vec3(k*.17,.1+.3*open-abs(k)*.04,0.),.068),.06); }
  vec3 tip=mix(vec3(-.2,.04,.06),vec3(-.3,.12,.02),open); tip=mix(tip,vec3(-.13,.31,.05),up);
  if(up>.02) for(int i=0;i<3;i++) d=smin(d,cap(p,vec3(-.02,.09-float(i)*.095,.13),vec3(.13,.09-float(i)*.095,.13),.05*up),.03);
  return smin(d,cap(p,vec3(-.1,.03,.05),tip,.075+.012*up),.05); }
float body(vec3 p){
  p.y-=hop; p.y=(p.y+.95)/tall-.95; p.xz*=sqrt(tall);
  p.xz*=rot(lean.x*.35+spin); p.xy*=rot(-roll); p.yz*=rot(-lean.y*.25);
  float d=m>.995?form(fb,p):m<.005?form(fa,p):mix(form(fa,p),form(fb,p),m);
  float l=length(pull); if(l>.05) d=smin(d,cap(p,vec3(0.),pull,.2+.16/(1.+l)),.5);
  if(drops>.02) for(int i=0;i<3;i++){ float a=t*1.9+float(i)*2.09; d=smin(d,length(p-vec3(1.02*cos(a),1.05+.2*sin(a*1.3),.62*sin(a))*vec3(1.,mix(.4,1.,drops),1.))-.15*drops,.26); }
  return d*.86; }
float map(vec3 p){ float d=min(hand(p,hl,-1.),hand(p,hr,1.)); return min(d,body(p)); }
float seg(vec2 p,vec2 a,vec2 b){ p-=a; b-=a; return length(p-b*clamp(dot(p,b)/dot(b,b),0.,1.)); }
float eye(float id,vec2 p,float s){
  vec2 q=vec2(p.x*s,p.y); // Outwards is to the right for both.
  if(id<.5) return (length(vec2(q.x-q.y*.12,max(abs(q.y)-.11*blink,0.)))-.098*mix(.45,1.,blink));
  if(id<1.5) return min(seg(q,vec2(-.14,-.05),vec2(0.,.09)),seg(q,vec2(.14,-.05),vec2(0.,.09)))-.045;
  if(id<2.5) return min(seg(q,vec2(-.11),vec2(.11)),seg(q,vec2(-.11,.11),vec2(.11,-.11)))-.042;
  if(id<3.5) return seg(q,vec2(-.13,.0),vec2(.13,-.02))-.036;
  if(id<4.5) return s<0.?min(seg(p,vec2(-.14,.17),vec2(.06,0.)),seg(p,vec2(-.14,-.17),vec2(.06,0.)))-.05:(fract(t*1.1)<.5?seg(p,vec2(-.2,-.17),vec2(.12,-.17))-.05:9.);
  if(id<5.5) return length(p)-.185*mix(.5,1.,blink);
  return s<0.?seg(q,vec2(-.13,0.),vec2(.13,.03))-.045:length(vec2(q.x,max(abs(q.y)-.09*blink,0.)))-.11; }
vec3 place(float id){ return id<.5?vec3(0.,.02,1.):id<1.5?vec3(-.42,.12,1.1):id<2.5?vec3(-.02,.14,.82):id<3.5?vec3(0.,.04,.95):id<4.5?vec3(-.24,.12,.68):id<5.5?vec3(-.1,-.62,.85):vec3(0.,-.42,.95); }
float face(vec3 p){
  if(cos(spin)<.2) return 9.;
  p.y-=hop; p.y=(p.y+.95)/tall-.95; p.x*=sqrt(tall); p.xy*=rot(-roll); p.x-=sin(spin);
  vec3 a=mix(place(fa),place(fb),m); vec2 f=(p.xy-a.xy-look*vec2(.24,.17))/a.z; float s=f.x<0.?-1.:1.; f.x-=s*.31;
  return mix(eye(ea,f,s),eye(eb,f,s),em)*a.z; }
vec3 env(vec3 r){
  float top=smoothstep(.74,.8,r.y)*smoothstep(.985,.93,r.y)*smoothstep(.56,.46,abs(r.x+.12)), left=smoothstep(.1,.0,abs(r.x+.8)-.07)*smoothstep(.6,.4,abs(r.y-.05)), right=smoothstep(.08,.0,abs(r.x-.86)-.02)*smoothstep(.55,.3,abs(r.y+.1));
  return vec3(.012,.014,.018)+vec3(1.,.97,.93)*(top*1.25+left*.7+right*.3+.05*smoothstep(.1,.9,r.y))+acc*(smoothstep(.15,-.75,r.z)*1.25+.1*smoothstep(.2,-.9,r.y)); }
void main(){
  vec2 uv=(gl_FragCoord.xy-view.xy)/view.z; float px=1./view.z;
  float disc=ring*smoothstep(px,-px,length(uv-vec2(0.,.02))-1.62);
  vec3 c=acc*mix(.82,1.06,smoothstep(-1.6,1.6,uv.y)); float al=disc;
  float under=exp(-pow(length((uv-vec2(0.,-1.12+hop*.05))/vec2(1.05-hop*.3,.13)),2.)); c*=1.-.55*under*disc; if(ring<.5){ c=vec3(0.); al=.38*under; }
  vec3 ro=vec3(0.,0.,7.), rd=normalize(vec3(uv,-7.));
  if(length(max(abs(uv)-vec2(2.05,2.5),0.))<.001){
    float z=4.7,near=1e3; bool hit=false; vec3 p;
    for(int i=0;i<STEPS;i++){ p=ro+rd*z; float d=map(p); near=min(near,d); if(d<.0016){hit=true;break;} z+=d; if(z>9.2)break; }
    float cover=hit?1.:smoothstep(px*1.3,0.,near);
    if(cover>0.){
      vec2 e=vec2(1.,-1.)*.0016; vec3 n=normalize(e.xyy*map(p+e.xyy)+e.yyx*map(p+e.yyx)+e.yxy*map(p+e.yxy)+e.xxx*map(p+e.xxx));
      float f=.07+.93*pow(1.-clamp(dot(n,-rd),0.,1.),4.); vec3 r=reflect(rd,n);
      float ao=clamp(map(p+n*.16)/.14,0.,1.);
      vec3 b=vec3(.006,.007,.01)+env(r)*mix(.42,1.,f)*mix(.35,1.,ao)+acc*.035*max(0.,-n.y);
      if(n.z>.12&&body(p)<.006){ float q=face(p); b=mix(b,vec3(1.,.98,.94)*1.3,smoothstep(px*1.2,-px*1.2,q)); b+=mix(acc,vec3(1.),.3)*.16*exp(-max(q,0.)*13.); }
      if(!hit) b=mix(vec3(.01),acc,.3);
      float all=cover+al*(1.-cover); c=mix(c*al,b,cover)/max(1e-4,all); al=all;
    } }
  c=mix(c,vec3(dot(c,vec3(.25,.6,.15)))*.8,grey); c=c/(1.+max(vec3(0.),c-.75)*.7);
  o=vec4(pow(max(c,0.),vec3(1./2.2))*al,al); }`;

// The flat face: the logo, and the mascot where there is no WebGL.
function flat(x, cx, cy, r, { kind = 0, color, eyes = 0, puddle = false, ring = 1 } = {}) {
  const at = (a, b) => [cx + a * r, cy - b * r], go = (kindOf, ...p) => { const q = []; for (let k = 0; k < p.length; k += 2) q.push(...at(p[k], p[k + 1])); x[kindOf](...q); };
  x.save(); x.fillStyle = color; x.beginPath(); x.arc(cx, cy, r, 0, 7); if (ring) x.fill(); x.beginPath(); x.arc(cx, cy, r * .91, 0, 7); x.clip();
  x.fillStyle = '#090b0c'; x.beginPath();
  if (puddle) x.ellipse(...at(0, -.55), r * .85, r * .32, 0, 0, 7);
  else if (kind === 2) { x.roundRect(...at(-.68, .4), r * 1.36, r * 1.7, r * .36); for (const s of [-1, 1]) { x.rect(...at(s * .34 - .04, .62), r * .08, r * .3); x.moveTo(...at(s * .34 + .1, .66)); x.arc(...at(s * .34, .66), r * .1, 0, 7); } }
  else if (kind === 1) { go('moveTo', -.74, -1.2); go('bezierCurveTo', -.8, -.3, -.76, .2, -.66, .82); go('quadraticCurveTo', -.42, .66, -.24, .46); go('quadraticCurveTo', 0, .52, .24, .46); go('quadraticCurveTo', .42, .66, .66, .82); go('bezierCurveTo', .76, .2, .8, -.3, .74, -1.2); }
  else { go('moveTo', -.76, -1.2); go('bezierCurveTo', -.84, -.2, -.62, .3, -.3, .5); go('bezierCurveTo', -.12, .62, .02, .84, .5, .84); go('bezierCurveTo', .3, .7, .24, .56, .34, .46); go('bezierCurveTo', .68, .22, .82, -.3, .76, -1.2); }
  x.fill(); x.fillStyle = x.strokeStyle = '#fbf7ee'; x.lineWidth = r * .11; x.lineCap = x.lineJoin = 'round';
  const y = puddle ? -.52 : -.12;
  for (const s of [-1, 1]) {
    const e = s * .29, line = (...p) => { x.beginPath(); for (let k = 0; k < p.length; k += 2) go(k ? 'lineTo' : 'moveTo', e + p[k], y + p[k + 1]); x.stroke(); };
    if (eyes === 1) line(-.14, -.06, 0, .1, .14, -.06);
    else if (eyes === 2) { line(-.1, -.1, .1, .1); line(-.1, .1, .1, -.1); }
    else if (eyes === 3 || (eyes === 6 && s < 0)) line(-.13, 0, .13, 0);
    else if (eyes === 4) s < 0 ? line(-.1, .15, .08, 0, -.1, -.15) : line(-.14, -.15, .14, -.15);
    else { x.beginPath(); if (eyes === 5) x.arc(...at(e, y), r * .19, 0, 7); else { x.save(); x.translate(...at(e, y)); x.rotate(s * .12); x.roundRect(-r * .115, -r * .25, r * .23, r * .5, r * .115); x.restore(); } x.fill(); }
  }
  x.restore();
}

class Mascot {
  constructor(canvas, { box, color = '#19b5f1', still = false, ring = true } = {}) {
    Object.assign(this, { canvas, box: box || canvas, still, name: 'idle', kind: 0, lively: 1, t: 0, age: 9, quality: 0, slow: 0, frames: 0 });
    this.color = hex(color); this.acc = [...this.color]; this.grey = 0;
    this.fa = this.fb = this.ea = this.eb = 0; this.m = this.em = 1; this.mv = 0; this.drops = 0;
    this.ring = ring ? 1 : 0; this.spin = this.roll = this.sv = 0; this.drift = [0, 0]; this.busy = false; this.before = null;
    this.tall = 1; this.tv = 0; this.hop = 0; this.hv = 0; this.pull = [0, 0]; this.pv = [0, 0]; this.look = [0, 0]; this.lean = [0, 0]; this.aim = [0, 0];
    this.hands = states.idle.hands(0); this.next = 2.5; this.blink = 1; this.held = null;
    try { this.setup(); } catch (error) { console.warn(error); this.gl = null; }
    if (!this.gl) this.ctx = canvas.getContext('2d');
    this.play(); this.visible = true;
    new IntersectionObserver(([e]) => { this.visible = e.isIntersecting; this.wake(); }).observe(canvas);
    new ResizeObserver(() => this.wake()).observe(canvas);
    document.addEventListener('visibilitychange', () => this.wake());
    canvas.addEventListener('webglcontextlost', e => { e.preventDefault(); this.lost = true; });
    canvas.addEventListener('webglcontextrestored', () => { this.setup(); this.lost = false; this.wake(); });
    this.wake();
  }
  setup() {
    const gl = this.canvas.getContext('webgl2', { antialias: false, alpha: true, powerPreference: 'low-power' });
    if (!gl) return;
    this.programs = [72, 44].map(steps => {
      const p = gl.createProgram();
      for (const [kind, text] of [[gl.VERTEX_SHADER, VS], [gl.FRAGMENT_SHADER, FS.replace('STEPS', steps)]]) { const s = gl.createShader(kind); gl.shaderSource(s, text); gl.compileShader(s); gl.attachShader(p, s); if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw Error(gl.getShaderInfoLog(s)); }
      gl.linkProgram(p); if (!gl.getProgramParameter(p, gl.LINK_STATUS)) throw Error(gl.getProgramInfoLog(p));
      const u = {}; for (let k = gl.getProgramParameter(p, gl.ACTIVE_UNIFORMS); k--;) { const { name } = gl.getActiveUniform(p, k); u[name] = gl.getUniformLocation(p, name); }
      return { p, u };
    });
    gl.bindVertexArray(gl.createVertexArray()); this.gl = gl;
  }
  get state() { return states[this.name]; }
  set(name) {
    if (name === this.name) return;
    this.name = name; this.age = 0; const s = this.state;
    if (this.fb !== s.form) { this.fa = this.m > .5 ? this.fb : this.fa; this.fb = s.form; this.m = 0; this.mv = 0; if (!s.calm && !this.still) this.spin -= 6.283; }
    if (this.eb !== s.eyes) { this.ea = this.eb; this.eb = s.eyes; this.em = 0; }
    if (s.calm) { this.held = null; this.aim = [0, 0]; }
    if (name === 'stopped') { this.hop = this.hv = this.tv = 0; this.tall = 1; this.pull = [0, 0]; this.pv = [0, 0]; this.m = this.em = 1; this.spin = this.sv = this.roll = 0; this.lean = [0, 0]; this.drift = [0, 0]; }
    else { this.tv += 2.6; if (name === 'done') this.hv = 4.6; if (name === 'approval') this.hv = 2; }
    this.wake();
  }
  setColor(h) { this.color = hex(h); this.wake(); }
  setKind(k) { this.kind = k; this.tv += 3; this.wake(); }

  advance(dt) {
    const s = this.state, live = this.lively, ease = r => this.still ? 1 : 1 - Math.exp(-dt * r); this.age += dt;
    if (!s.calm) this.t += dt * (.5 + .5 * live);
    const spring = (at, speed, to, k, drag) => { speed += (to - at) * k * dt; speed *= Math.exp(-drag * dt); return [at + speed * dt, speed]; };
    if (this.still) { this.spin = this.roll = 0; this.m = this.em = 1; this.tall = 1; this.hop = 0; this.pull = [0, 0]; }
    else {
      [this.m, this.mv] = spring(this.m, this.mv, 1, 170, 17 - 4 * live); this.em = Math.min(1, this.em + dt * 7);
      [this.spin, this.sv] = spring(this.spin, this.sv, 0, 95, 13); this.roll = mix(this.roll, clamp(this.drift[0] * .5, -.6, .6), ease(9));
      const breath = s.calm ? 1 : 1 + .018 * S(this.t * 1.6);
      [this.tall, this.tv] = spring(this.tall, this.tv, breath, 210, 9 - 4 * live); this.tall = clamp(this.tall, .62, 1.4);
      const desk = this.name === 'desktop' ? .16 * S(this.t * 2.2) : 0;
      this.hv -= 15 * dt * (this.hop > 0 ? 1 : 0); this.hop += this.hv * dt;
      if (this.hop < 0) { this.tv += Math.max(-5, this.hv * .9); this.hop = 0; this.hv = 0; }
      this.sway = desk;
      for (let a = 0; a < 2; a++) { const to = this.held ? this.held[a] : 0; [this.pull[a], this.pv[a]] = spring(this.pull[a], this.pv[a], to, this.held ? 420 : 240, this.held ? 26 : 11 - 5 * live); }
      if (this.t > this.next) { const q = (this.t - this.next) / .16; this.blink = Math.abs(1 - q); if (q >= 2) { this.blink = 1; this.next = this.t + 2 + 3.5 * Math.random(); } }
    }
    const h = s.hands(this.t), k = this.name === 'stopped' ? 1 : ease(this.name === 'shell' ? 24 : 11);
    for (let a = 0; a < 8; a++) this.hands[a] = mix(this.hands[a], h[a], k);
    this.drops = mix(this.drops, s.drops || 0, ease(6)); this.grey = mix(this.grey, s.grey ? 1 : 0, s.grey ? 1 : ease(8));
    const to = s.color ? hex(s.color) : this.color; for (let a = 0; a < 3; a++) this.acc[a] = mix(this.acc[a], to[a], ease(9));
    for (let a = 0; a < 2; a++) {
      const wish = s.look ? s.look[a] : this.aim[a];
      this.look[a] = mix(this.look[a], wish, ease(12)); this.lean[a] = mix(this.lean[a], (s.calm ? 0 : wish) + (this.still ? 0 : this.drift[a]), ease(7));
    }
  }

  // ---- Play. None of this tells the page anything.
  play() {
    const c = this.canvas, free = () => !this.still && !this.state.calm;
    const spot = e => { const r = c.getBoundingClientRect(); return [(e.clientX - r.left - this.cx) / this.unit, (this.cy - (e.clientY - r.top)) / this.unit]; };
    const over = p => Math.hypot(p[0], p[1]) < 1.15;
    c.addEventListener('pointerdown', e => {
      const p = spot(e); if (!free() || !over(p)) return;
      this.start = p; this.held = [0, 0]; this.tv -= 3.4 * this.lively; c.setPointerCapture(e.pointerId); e.preventDefault(); this.wake();
    });
    addEventListener('pointermove', e => {
      if (!this.unit) return; const p = spot(e), was = this.last; this.last = p;
      if (e.pointerType !== 'touch' || this.held) this.aim = [clamp(p[0] / 2.4, -1, 1), clamp(p[1] / 2, -1, 1)];
      if (this.held) { const q = [p[0] - this.start[0] * .3, p[1] - this.start[1] * .3], l = Math.hypot(...q) || 1, far = Math.min(l, 1.75); this.held = l > .45 ? q.map(v => v / l * far) : [0, 0]; }
      else if (free() && was && over(p)) this.tv += clamp((p[1] - was[1]) * 5 * this.lively, -1, 1);
      c.style.cursor = free() && (this.held || over(p)) ? 'grab' : ''; this.touched = performance.now(); this.wake();
    }, { passive: true });
    for (const kind of ['pointerup', 'pointercancel']) addEventListener(kind, () => { this.held = null; });
    document.documentElement.addEventListener('pointerleave', () => { this.aim = [0, 0]; });
  }

  // ---- Drawing
  wake() {
    if (this.running || !this.visible || document.hidden || this.lost) return;
    this.running = true; this.time = performance.now(); requestAnimationFrame(t => this.tick(t));
  }
  tick(time) {
    const resting = this.name === 'idle' && this.age > 3 && !this.held && !this.busy && performance.now() - (this.touched || 0) > 2500;
    if (resting && time - this.time < 30) return void requestAnimationFrame(t => this.tick(t));
    const gap = time - this.time; this.time = time;
    if (!this.visible || document.hidden || this.lost) { this.running = false; return; }
    this.before?.(clamp(gap / 1000, .001, .3));
    for (let left = clamp(gap / 1000, .001, .05); left > 0; left -= .012) this.advance(Math.min(left, .012));
    this.draw();
    // Nothing moves any more, so nothing is drawn.
    if (!this.busy && (this.still || (this.state.calm && this.age > 3))) { this.running = false; return; }
    if (!resting && this.gl && gap < 120) {
      // Fewer pixels and steps on slow computers. The page stays as it is.
      this.slow = mix(this.slow || gap, gap, .05);
      if (++this.frames > 24 && this.slow > 19.5 && this.quality < 3) { this.quality++; this.frames = 0; this.slow = 0; }
    }
    requestAnimationFrame(t => this.tick(t));
  }
  draw() {
    const { canvas, gl } = this, r = canvas.getBoundingClientRect(), b = this.box.getBoundingClientRect();
    const scale = Math.min(devicePixelRatio || 1, gl ? 1.35 : 2) * (gl ? [1, .75, .55, .4][this.quality] : 1), w = Math.max(1, Math.round(r.width * scale)), h = Math.max(1, Math.round(r.height * scale));
    if (canvas.width !== w || canvas.height !== h) { canvas.width = w; canvas.height = h; }
    this.unit = Math.min(b.width / 3.9, b.height / 3.5); this.cx = b.left - r.left + b.width / 2; this.cy = b.top - r.top + b.height / 2;
    if (!gl) { this.ctx.clearRect(0, 0, w, h); return flat(this.ctx, this.cx * scale, this.cy * scale, this.unit * 1.62 * scale, { kind: this.kind, color: this.grey > .5 ? '#6d716f' : css(this.acc), eyes: this.eb, puddle: this.fb === 5, ring: this.ring }); }
    const { p, u } = this.programs[this.quality > 1 ? 1 : 0], one = (n, v) => gl.uniform1f(u[n], v);
    gl.viewport(0, 0, w, h); gl.useProgram(p);
    gl.uniform3f(u.view, this.cx * scale, h - this.cy * scale, this.unit * scale); gl.uniform3fv(u.acc, this.acc);
    for (const n of ['kind', 'fa', 'fb', 'ea', 'eb', 'em', 'blink', 'drops', 'grey', 'tall', 'ring', 'spin', 'roll']) one(n, this[n]);
    one('t', this.t); one('m', clamp(this.m, 0, 1.12)); one('hop', this.hop + (this.sway || 0));
    gl.uniform2fv(u.look, this.look); gl.uniform2fv(u.lean, this.lean); gl.uniform3f(u.pull, this.pull[0], this.pull[1], 0);
    gl.uniform4fv(u.hl, this.hands.slice(0, 4)); gl.uniform4fv(u.hr, this.hands.slice(4));
    // Only the square around it needs work.
    const half = this.unit * 2.55 * scale, x = Math.max(0, Math.floor(this.cx * scale - half)), y = Math.max(0, Math.floor(h - this.cy * scale - half));
    gl.disable(gl.SCISSOR_TEST); gl.clearColor(0, 0, 0, 0); gl.clear(gl.COLOR_BUFFER_BIT); gl.enable(gl.SCISSOR_TEST); gl.scissor(x, y, Math.ceil(half * 2), Math.ceil(half * 2));
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }
}
Mascot.mark = (canvas, color, kind = 0) => { const x = canvas.getContext('2d'), h = canvas.width / 2; x.clearRect(0, 0, h * 2, h * 2); flat(x, h, h, h * .97, { color, kind }); };
window.Mascot = Mascot;
}
