// Usage: node tools/golden/theme-colors.mjs <code-oss dir> <theme.json | --empty> <out.json>
// Resolves every key of SHELL_COLOR_KEYS (crates/theme/src/lib.rs) through Code-OSS's own colour
// registry for a dark theme: the theme's value (include chain merged, child wins), else the registry
// default. Writes {key: "#rrggbbaa" | "@other.key" | null}.
import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const [root, themeArg, out] = process.argv.slice(2);
if (!root || !themeArg || !out) { console.error('usage: theme-colors.mjs <code-oss dir> <theme.json|--empty> <out.json>'); process.exit(2); }
const lib = readFileSync(new URL('../../crates/theme/src/lib.rs', import.meta.url), 'utf8');
const block = lib.slice(lib.indexOf('SHELL_COLOR_KEYS'));
const keys = [...block.slice(0, block.indexOf('];')).matchAll(/"([^"]+)"/g)].map(m => m[1]);

const oss = p => import(pathToFileURL(resolve(root, 'out/vs', p)).href);
const { parse } = await oss('base/common/json.js');
const { Color } = await oss('base/common/color.js');
const { getColorRegistry, isColorDefaults } = await oss('platform/theme/common/colorUtils.js');
// Importing these registers the colours.
for (const f of ['baseColors', 'chartsColors', 'editorColors', 'inputColors', 'listColors', 'menuColors', 'minimapColors', 'miscColors', 'quickpickColors', 'searchColors']) await oss(`platform/theme/common/colors/${f}.js`);
await oss('editor/common/core/editorColorRegistry.js');
await oss('workbench/common/theme.js');

function loadColors(file) {
  const json = parse(readFileSync(file, 'utf8'));
  const parent = json.include ? loadColors(join(dirname(file), json.include)) : {};
  return { ...parent, ...(json.colors ?? {}) };
}
const themeColors = themeArg === '--empty' ? {} : loadColors(resolve(themeArg));
const registry = getColorRegistry();
const theme = {
  type: 'dark',
  label: 'golden',
  getColor(id, useDefault) {
    const v = themeColors[id];
    if (v) return Color.fromHex(v);
    return useDefault !== false ? registry.resolveDefaultColor(id, this) : undefined;
  },
  defines(id) { return Object.hasOwn(themeColors, id); },
};
const hex = n => Math.round(n).toString(16).padStart(2, '0');
const result = {};
const unregistered = [];
const queue = [...keys];
for (let k; (k = queue.shift()) !== undefined;) {
  if (k in result) continue;
  if (!registry.getColors().some(c => c.id === k)) unregistered.push(k);
  // Empty theme: a default that is just another key's name stays a reference ("@key"), so the
  // theme's own value for that key can be used. Computed defaults (transforms) are baked for the dark base.
  const defaults = registry.getColors().find(c => c.id === k)?.defaults;
  const raw = isColorDefaults(defaults) ? defaults.dark : defaults;
  if (themeArg === '--empty' && typeof raw === 'string' && raw[0] !== '#') { result[k] = '@' + raw; queue.push(raw); continue; }
  const c = theme.getColor(k);
  result[k] = c ? '#' + hex(c.rgba.r) + hex(c.rgba.g) + hex(c.rgba.b) + hex(c.rgba.a * 255) : null;
}
if (unregistered.length) console.warn('not in the colour registry (theme value or null only):', unregistered.join(', '));
writeFileSync(out, JSON.stringify(result, null, 1) + '\n');
console.log(Object.keys(result).length, 'entries (', keys.length, 'keys,', Object.values(result).filter(v => v === null).length, 'null) ->', out);
