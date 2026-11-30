// Rebuild the native preview's assets and data from the supplied reference.
import { readFileSync, writeFileSync, mkdirSync, existsSync } from 'node:fs';
const dir = new URL('.', import.meta.url);
const read = name => readFileSync(new URL('../../../design/references/kazzu-universal/' + name, dir), 'utf8');
const write = (name, data) => writeFileSync(new URL(name, dir), data);
const html = read('kazzu-universal.html');
const data = JSON.parse(read('content.json'));
const tokens = JSON.parse(read('css-tokens.json'));
const assets = new URL('assets/', dir);
mkdirSync(assets, {recursive:true});
const icons = Object.fromEntries([...html.match(/const ICONS = \{([\s\S]*?)\n\};/)[1].matchAll(/(\w+)\s*:\s*'([^']+)'/g)].map(([,name,path]) => [name,path]));
for (const [name, path] of Object.entries(icons)) {
  const fill = ['play','pause','next','prev'].includes(name) ? 'white' : 'none';
  write('assets/' + name + '.svg', `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="${fill}" stroke="white" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="${path}"/></svg>\n`);
}
for (const [name, cls, color] of [['mark', 'kz-mark-svg', '#473a1f'], ['word', 'kz-word-svg', '#e7e6e4']]) {
  const svg = [...html.matchAll(/<svg[^>]*class="([^"]+)"[^>]*>[\s\S]*?<\/svg>/g)].find(match => match[1] === cls)[0];
  write('assets/' + name + '.svg', svg.replaceAll('currentColor', color) + '\n');
}
for (const [svg] of html.matchAll(/<svg class="bg-shape bs-([123])"[^>]*>[\s\S]*?<\/svg>/g)) {
  const shape = svg.match(/bs-([123])/)[1];
  write('assets/blob-' + shape + '.svg', svg.replace('<svg ', '<svg xmlns="http://www.w3.org/2000/svg" ') + '\n');
}
const colorSource = html.slice(html.indexOf('function hexToRgb('), html.indexOf('function applyScheme('));
const buildScheme = new Function(colorSource + '\nreturn buildScheme;')();
const palette = (seed, dark) => {
  const p = buildScheme(seed, dark);
  return `{ bg: ${p.surface}, player: ${p.surfaceContainerLow}, card: ${p.surfaceContainer}, high: ${p.surfaceContainerHigh}, text: ${p.onSurface}, muted: ${p.onSurfaceVariant}, outline: ${p.outline}, accent: ${p.primary}, on-accent: ${p.onPrimary}, selected: ${p.primaryContainer} }`;
};
// Use the HTML's geometric fallback when its relative capas/ image is absent.
const source = html.slice(html.indexOf('function coverUrl('), html.indexOf('const trackCover'));
const coverUrl = new Function(source + '\nreturn coverUrl;')();
const cover = t => {
  const sourceImage = t.image && new URL('../../../design/references/kazzu-universal/' + t.image, dir);
  if (sourceImage && existsSync(sourceImage)) {
    const name = 'assets/source-' + t.id + '.' + t.image.split('.').pop();
    write(name, readFileSync(sourceImage));
    return '@image-url("' + name + '")';
  }
  write('assets/cover-' + t.id + '.svg', decodeURIComponent(coverUrl(t.art, t.motif).split('charset=utf-8,')[1].slice(0,-1)) + '\n');
  return '@image-url("assets/cover-' + t.id + '.svg")';
};
const quote = x => JSON.stringify(String(x));
const asset = name => '@image-url("assets/' + name + '.svg")';
const tile = p => `        { title: ${quote(p.title)}, subtitle: ${quote(p.sub || '')}, tone: ${p.art}, glyph: ${quote(p.glyph || '')} }`;
const rawSettings = html.slice(html.indexOf('const CX_CATS = ') + 'const CX_CATS = '.length);
const settings = new Function('return ' + rawSettings.slice(0, rawSettings.indexOf('\n];') + 2))();
const replayStart = html.indexOf('const RP = {');
const replayEnd = html.indexOf('function rpDelta(', replayStart);
const replay = new Function('TRACKS', 'Date', html.slice(replayStart, replayEnd) +
  '\nreturn [[0,0],[0,6],[0,29],[0,364],[0,89],[0,729]].map(([a,b]) => ({...rpAgg(a,b), activity: RP_DATA.slice(a,b+1).map(d => d.min)}));');
// The demo history uses a fixed date so generating it twice gives the same catalog.
const demoDate = class extends Date {
  static now() { return Date.UTC(2026, 0, 5, 12); }
  getDay() { return this.getUTCDay(); }
};
const replaySets = replay(data.tracks, demoDate);
const replayEntry = (name, detail) => `{ title: ${quote(name)}, detail: ${quote(detail)} }`;
const replayList = list => '[' + list.join(', ') + ']';
const creditsStart = html.indexOf('const META = {');
const creditsEnd = html.indexOf('const QUAL', creditsStart);
const credits = new Function(html.slice(creditsStart, creditsEnd) + '\nreturn META;')();
const texture = data.tracks.map(t => `        { id: ${quote(t.id)}, title: ${quote(t.title)}, artist: ${quote(t.artist)}, album: ${quote(t.album)}, duration: ${t.duration}, position: ${t.pos}, tint: ${t.tint}, art: ${t.art}, cover: ${cover(t)}, year: ${quote(credits[t.id]?.y || "Não informado")}, writer: ${quote(credits[t.id]?.w || "Não informada")}, producer: ${quote(credits[t.id]?.p || "Não informada")}, lyrics: [${(t.lyrics || []).map(quote).join(', ')}] }`);
let index = 0;
const groups = settings.map(c => `        { title: ${quote(c.title)}, icon: ${asset(c.icon)}, sections: [\n${c.sections.map(s => `            { title: ${quote(s.title)}, items: [\n${s.items.map(i => `                { index: ${index++}, key: ${quote(i.k)}, title: ${quote(i.t)}, subtitle: ${quote(i.d || '')}, kind: ${quote(i.ty)}, detail: ${quote(i.v || '')}, options: [${(i.o || []).map(quote).join(', ')}], initial: ${Number(i.dv) || 0}, minimum: ${i.min ?? 0}, maximum: ${i.max ?? 100}, unit: ${quote(i.u || '')}, backend: ${!!i.be} }`).join(',\n')}\n            ] }`).join(',\n')}\n        ] }`);
write('catalog.slint', `// Generated by generate-data.mjs.
export struct Scheme { bg: color, player: color, card: color, high: color, text: color, muted: color, outline: color, accent: color, on-accent: color, selected: color }
export struct Song { id: string, title: string, artist: string, album: string, duration: int, position: int, tint: color, art: color, cover: image, year: string, writer: string, producer: string, lyrics: [string] }
export struct Entry { title: string, subtitle: string, tone: color, glyph: string }
export struct Category { title: string, tone: color, track: int }
export struct Stat { eyebrow: string, big: string, caption: string, who: string, meta: string }
export struct ReplayEntry { title: string, detail: string }
export struct ReplayData { minutes: int, hours: string, plays: int, average: int, longest: int, favorite-hour: int, track-count: int, artist-count: int, top: [int], chart: [float], artists: [ReplayEntry], albums: [ReplayEntry], genres: [ReplayEntry], devices: [ReplayEntry], formats: [ReplayEntry], quality: [ReplayEntry], discoveries: [ReplayEntry] }
export struct Preference { index: int, key: string, title: string, subtitle: string, kind: string, detail: string, options: [string], initial: float, minimum: float, maximum: float, unit: string, backend: bool }
export struct PreferenceGroup { title: string, items: [Preference] }
export struct PreferencePage { title: string, icon: image, sections: [PreferenceGroup] }
export global Catalog {
    out property <[Scheme]> light: [${data.tracks.map(t => palette(t.art, false)).join(',\n        ')}];
    out property <[Scheme]> dark: [${data.tracks.map(t => palette(t.art, true)).join(',\n        ')}];
    out property <[Song]> songs: [
${texture.join(',\n')}
    ];
    out property <[Entry]> all-playlists: [\n${[...data.library.playlists, ...data.suggested].map(tile).join(",\n")}\n    ];
    out property <[Entry]> playlists: [
${data.library.playlists.map(tile).join(',\n')}
    ];
    out property <[Entry]> suggested: [
${data.suggested.map(tile).join(',\n')}
    ];
    out property <[Entry]> artists: [
${data.library.artists.map(tile).join(',\n')}
    ];
    out property <[bool]> initial-offline: [${data.tracks.map(() => "false").join(", ")}];
    out property <[bool]> initial-likes: [${data.tracks.map(() => "false").join(", ")}];
    out property <[float]> initial-settings: [${settings.flatMap(c => c.sections.flatMap(s => s.items.map(i => Number(i.dv) || 0))).join(", ")}];
    out property <[int]> indices: [${data.tracks.map((_,i) => i).join(", ")}];
    out property <[int]> albums: [${data.tracks.flatMap((t,i,a) => a.findIndex(x => x.artist === t.artist && x.album === t.album) === i ? [i] : []).join(', ')}];
    out property <[Category]> categories: [
${data.categories.map(c => `        { title: ${quote(c.title)}, tone: ${c.color}, track: ${data.tracks.findIndex(t => t.id === c.track)} }`).join(',\n')}
    ];
    out property <[ReplayData]> replay: [
${replaySets.map(r => {
    const ordered = obj => Object.entries(obj).sort((a,b) => b[1] - a[1]).map(([name,value]) => replayEntry(name, Math.round(value) + ' min'));
    const activity = Array.from({length: Math.min(30, r.activity.length)}, (_,i) => {
        const size = Math.min(30, r.activity.length);
        const days = r.activity.slice(Math.floor(i * r.activity.length / size), Math.floor((i + 1) * r.activity.length / size));
        return days.reduce((a,b) => a + b, 0) / days.length / 150;
    }).reverse();
    return `        { minutes: ${r.min}, hours: ${quote((r.min / 60).toFixed(r.min >= 600 ? 0 : 1).replace('.', ','))}, plays: ${r.plays}, average: ${Math.round(r.avg)}, longest: ${r.longest}, favorite-hour: ${r.favHour}, track-count: ${r.top.length}, artist-count: ${r.artistList.length}, top: ${replayList(r.top.slice(0, 10).map(x => x.i))}, chart: ${replayList(activity.map(x => x.toFixed(3)))}, artists: ${replayList(r.artistList.slice(0,8).map(x => replayEntry(x.name, Math.round(x.m) + ' min')))}, albums: ${replayList(r.albumList.slice(0,3).map(x => replayEntry(x.name,x.artist)))}, genres: ${replayList(ordered(r.genres))}, devices: ${replayList(ordered(r.dev))}, formats: ${replayList(ordered(r.fmt))}, quality: ${replayList(ordered({'Hi-Res':r.q.hires, Lossless:r.q.lossless, Padrão:r.q.std, 'Bit-perfect':r.bp}))}, discoveries: ${replayList(r.discoveredArtists.slice(0,4).map(x => replayEntry(x,'Artista novo')))} }`;
}).join(',\n')}
    ];
    out property <[Stat]> stats: [
${data.library.stats.map(s => '        { ' + ['eyebrow','big','caption','who','meta'].map(k => k + ': ' + quote(s[k])).join(', ') + ' }').join(',\n')}
    ];
    out property <[PreferencePage]> settings: [
${groups.join(',\n')}
    ];
}
`);
const themeSource = read('theme.slint');
const keys = {bg:'bg',card:'card','card-hover':'card-hover',text:'text','text-2':'text-2','text-3':'text-3',accent:'accent','on-accent':'on-accent','accent-container':'accent-container',line:'line','radius-card':'radius-card','radius-tile':'radius-tile','island-h':'island-h',pad:'pad'};
let theme = themeSource;
for (const [prop,key] of Object.entries(keys)) {
  theme = theme.replace(new RegExp('(property <\\w+> '+prop+': )[^;]+;'), (_, prefix) => prefix + tokens['--' + key] + ';');
}
theme = theme.trimEnd().replace(/\n}$/, '\n    out property <color> player: ' + tokens['--bg-player'] + ';\n}');
const roles = {bg:'bg',card:'card','card-hover':'high',text:'text','text-2':'muted','text-3':'outline',accent:'accent','on-accent':'on-accent','accent-container':'selected',line:'outline',player:'player'};
for (const [prop, role] of Object.entries(roles)) {
  theme = theme.replace(new RegExp('(property <color> '+prop+': )[^;]+;'), (_, prefix) =>
    prefix + (prop === 'bg' ? 'root.amoled ? black : ' : '') + 'root.scheme.' + role + ';');
}
theme = theme.replace(/(property <color> glass: )[^;]+;/, '$1root.scheme.high.with-alpha(root.glass-opacity);');
theme = theme.replace(/(property <length> rail-w: )[^;]+;/, (_, prefix) => prefix + '232px;');
theme = theme.replace(/^.*\n.*\n/, '// Generated from theme.slint, css-tokens.json, and the reference palette.\n');
theme = theme.replace('export global Theme {', `import { Catalog, Scheme } from "catalog.slint";

export global Theme {
    in-out property <float> glass-opacity: 0.90;
    in-out property <int> track-index;
    in-out property <bool> dark: true;
    in-out property <bool> amoled;
    private property <Scheme> scheme: root.dark ? Catalog.dark[root.track-index] : Catalog.light[root.track-index];`);
write('theme.slint', theme + '\n');
