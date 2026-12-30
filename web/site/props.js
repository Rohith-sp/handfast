// Things that float behind each part of the page. They are only decoration:
// tints of white and black, so they fit every color of the page.
{
const draw = (w, h, inside) => `<svg viewBox="0 0 ${w} ${h}">${inside}</svg>`;
const frame = inside => draw(160, 112, `<rect class="a" width="160" height="112" rx="16"/><path class="b" d="M16 0h128a16 16 0 0 1 16 16v10H0V16A16 16 0 0 1 16 0z"/><circle class="c" cx="16" cy="13" r="4"/><circle class="c" cx="29" cy="13" r="4"/><circle class="c" cx="42" cy="13" r="4"/>${inside}`);
const bars = list => list.map(([x, y, w, c = 'c', h = 7]) => `<rect class="${c}" x="${x}" y="${y}" width="${w}" height="${h}" rx="${h / 2}"/>`).join('');
const word = text => `<span>${text}</span>`;
const things = {
  term: frame(`<path class="l" d="M16 44l11 9-11 9"/>${bars([[36, 50, 62], [16, 74, 88, 'b'], [16, 90, 54, 'b']])}`),
  web: frame(`<rect class="c" x="56" y="8" width="90" height="10" rx="5"/><rect class="b" x="14" y="38" width="54" height="60" rx="8"/>${bars([[80, 42, 62], [80, 58, 50, 'b'], [80, 74, 58, 'b'], [80, 90, 34]])}`),
  app: frame(`<rect class="b" y="26" width="40" height="86"/>${bars([[54, 42, 86, 'b', 14], [54, 66, 60, 'b', 14]])}<rect class="c" x="102" y="88" width="42" height="14" rx="7"/>`),
  toggle: draw(100, 54, '<rect class="a" width="100" height="54" rx="27"/><circle class="c" cx="72" cy="27" r="20"/>'),
  slider: draw(150, 40, '<rect class="b" y="14" width="150" height="12" rx="6"/><rect class="a" y="14" width="96" height="12" rx="6"/><circle class="c" cx="96" cy="20" r="17"/>'),
  folder: draw(130, 100, '<path class="b" d="M10 12Q10 2 20 2h32l14 14h44q10 0 10 10v50H10z"/><rect class="a" y="28" width="130" height="70" rx="12"/>'),
  paper: draw(90, 116, `<path class="a" d="M12 0h50l28 28v76q0 12-12 12H12Q0 116 0 104V12Q0 0 12 0z"/><path class="c" d="M62 0l28 28H70q-8 0-8-8z"/>${bars([[16, 46, 56, 'b'], [16, 62, 46, 'b'], [16, 78, 56, 'b'], [16, 94, 30, 'b']])}`),
  pointer: draw(90, 110, '<path class="a" d="M8 4v84l22-19 16 36 18-8-16-35h32z"/>'),
  globe: draw(110, 110, '<circle class="a" cx="55" cy="55" r="53"/><g class="k"><ellipse cx="55" cy="55" rx="23" ry="53"/><path d="M2 55h106M10 28h90M10 82h90"/></g>'),
  link: draw(120, 66, '<g class="w"><rect x="7" y="13" width="62" height="40" rx="20"/><rect x="51" y="13" width="62" height="40" rx="20"/></g>'),
  lock: draw(90, 112, '<path class="w" d="M22 50V31a23 23 0 0 1 46 0v19"/><rect class="a" y="46" width="90" height="66" rx="16"/><circle class="b" cx="45" cy="73" r="10"/><rect class="b" x="41" y="76" width="8" height="20" rx="4"/>'),
  key: draw(140, 60, '<path class="a" fill-rule="evenodd" d="M30 0a30 30 0 0 1 28 20h74q8 0 8 8v22q0 6-7 6t-7-6V40h-12v8q0 6-7 6t-7-6v-8H58A30 30 0 1 1 30 0zm0 18a12 12 0 1 0 0 24 12 12 0 0 0 0-24z"/>'),
  card: draw(150, 96, `<rect class="a" width="150" height="96" rx="14"/><rect class="b" y="18" width="150" height="18"/>${bars([[14, 54, 60], [14, 72, 36, 'b']])}<circle class="c" cx="124" cy="72" r="11"/>`),
  mail: draw(140, 96, '<rect class="a" width="140" height="96" rx="14"/><path class="k" d="M8 14l62 44 62-44"/>'),
  shield: draw(100, 116, '<path class="a" d="M50 0l50 18v38q0 42-50 60Q0 98 0 56V18z"/><path class="l" d="M28 56l16 17 29-33"/>'),
  sign: draw(110, 110, '<path class="a" d="M33 0h44l33 33v44l-33 33H33L0 77V33z"/><rect class="c" x="22" y="48" width="66" height="14" rx="7"/>'),
  pause: draw(90, 90, '<circle class="a" cx="45" cy="45" r="45"/><rect class="b" x="27" y="24" width="13" height="42" rx="5"/><rect class="b" x="50" y="24" width="13" height="42" rx="5"/>'),
  face: draw(100, 100, '<circle class="a" cx="50" cy="50" r="50"/><rect class="b" x="28" y="34" width="13" height="30" rx="6.5"/><rect class="b" x="59" y="34" width="13" height="30" rx="6.5"/>'),
  drop: draw(80, 104, '<path class="a" d="M50 0c-4 20 30 36 30 66a40 38 0 0 1-80 0C0 38 34 30 50 0z"/><path class="c" d="M14 66q0-16 12-26-4 14-3 28t-3 10-6-12z"/>'),
  tick: draw(100, 100, '<rect class="a" width="100" height="100" rx="26"/><path class="l" d="M27 52l16 17 31-37"/>'),
  brick: draw(120, 74, '<rect class="b" x="14" width="30" height="20" rx="6"/><rect class="b" x="76" width="30" height="20" rx="6"/><rect class="a" y="12" width="120" height="62" rx="12"/>'),
  dollar: word('$'), pipe: word('|'), ls: word('ls'), and: word('&amp;&amp;'), tag: word('&lt;/&gt;'), at: word('@'), bang: word('!'), ask: word('?'), hi: word('hi'),
};
const rooms = {
  hero: 'folder web drop pointer term globe lock tick paper drop mail',
  shell: 'term dollar folder ls paper term and folder pipe paper term',
  browser: 'web link globe tag web at link globe web mail pointer',
  desktop: 'app toggle pointer slider app toggle app pointer slider app toggle',
  approval: 'lock card key bang shield mail lock ask card key shield',
  halt: 'sign pause sign bang pause sign sign pause sign bang sign',
  meet: 'face drop hi face drop face face drop face hi drop',
  built: 'tick brick tick brick brick tick brick tick brick tick brick',
};
// Left and top in percent, size in vmin, turn in degrees, and nearness.
const places = [[1, 13, 19, -14, .9], [18, 5, 10, 12, .4], [34, 84, 13, -9, .7], [47, 9, 12, 16, .5], [45, 62, 11, -18, .4], [86, 8, 15, 13, .8], [92, 44, 17, -10, 1], [84, 82, 14, 18, .7], [62, 88, 10, -12, .4], [-2, 78, 20, 12, 1], [66, 20, 8, 20, .3]];
for (const [name, list] of Object.entries(rooms)) {
  const back = document.createElement('div'); back.className = 'back'; back.setAttribute('aria-hidden', 'true');
  const all = list.split(' ').map((thing, k) => { const [x, y, size, turn, near] = places[k]; return [near, `<i style="left:${x}%;top:${y}%;--size:${size};--turn:${turn}deg;--near:${near};--k:${k}"><b>${things[thing]}</b></i>`]; });
  back.innerHTML = [all.filter(([near]) => near <= .6), all.filter(([near]) => near > .6)].map(sheet => `<div>${sheet.map(([, html]) => html).join('')}</div>`).join('');
  document.querySelector(`[data-room=${name}]`).prepend(back);
}
}
