// Usage: node --import ./tools/golden/css-hook.mjs tools/golden/color-registry.mjs <code-oss dir> <registry-out.json> <goldens-dir>
// Imports every Code-OSS compiled module under out/vs that calls registerColor, dumps the
// colour registry (all four theme-kind defaults per id), and generates resolved colour goldens
// for five bundled themes using Code-OSS's own resolution.
import './dom-stub.mjs';
globalThis.UIEvent ??= class {};

import { mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const [rootArg, registryOut, goldensDir] = process.argv.slice(2);
if (!rootArg || !registryOut || !goldensDir) {
  console.error('usage: node --import ./tools/golden/css-hook.mjs tools/golden/color-registry.mjs <code-oss dir> <registry-out.json> <goldens-dir>');
  process.exit(2);
}

const root = resolve(rootArg);
const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
const vsDir = resolve(root, 'out/vs');
const oss = p => import(pathToFileURL(resolve(vsDir, p)).href);

const { parse } = await oss('base/common/json.js');
const { Color } = await oss('base/common/color.js');
const { getColorRegistry, isColorDefaults } = await oss('platform/theme/common/colorUtils.js');

await oss('platform/theme/common/colorRegistry.js');

function findRegisterColorModules(dir, out = []) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) {
      findRegisterColorModules(full, out);
    } else if (entry.name.endsWith('.js')) {
      const src = readFileSync(full, 'utf8');
      if (src.includes('registerColor(')) out.push(full);
    }
  }
  return out;
}

const modules = findRegisterColorModules(vsDir)
  .map(p => relative(vsDir, p).replace(/\\/g, '/'))
  .filter(p => p !== 'platform/theme/common/colorUtils.js')
  .sort();

const failed = [];
for (const mod of modules) {
  try {
    await oss(mod);
  } catch (err) {
    failed.push({ module: mod, error: String(err?.message ?? err).split('\n')[0] });
  }
}

// The ANSI colours are registered by a function the terminal contribution calls, not at import time.
await (await oss('workbench/contrib/terminal/common/terminalColorRegistry.js')).registerColors();

const OP_NAMES = [
  'darken',
  'lighten',
  'transparent',
  'opaque',
  'oneOf',
  'lessProminent',
  'ifDefinedThenElse',
  'mix',
];

const hexByte = n => Math.round(n).toString(16).padStart(2, '0');
const formatHexA = c => '#' + hexByte(c.rgba.r) + hexByte(c.rgba.g) + hexByte(c.rgba.b) + hexByte(c.rgba.a * 255);
const round3 = n => Math.round(n * 1000) / 1000;

function serializeValue(v) {
  if (v === null || v === undefined) return null;
  if (typeof v === 'string') return v;
  if (v instanceof Color || (typeof v === 'object' && 'rgba' in v)) {
    const { r, g, b, a } = v.rgba;
    const rgbHex = '#' + hexByte(r) + hexByte(g) + hexByte(b);
    if (a === 1) return rgbHex;
    if (round3(Math.round(a * 255) / 255) === a) return rgbHex + hexByte(a * 255);
    return { op: 'transparent', value: rgbHex, factor: a };
  }
  if (typeof v === 'object' && 'op' in v) {
    const op = OP_NAMES[v.op];
    if (!op) throw new Error(`unknown transform op: ${v.op}`);
    switch (op) {
      case 'darken':
      case 'lighten':
      case 'transparent':
        return { op, value: serializeValue(v.value), factor: v.factor };
      case 'opaque':
        return { op, value: serializeValue(v.value), background: serializeValue(v.background) };
      case 'oneOf':
        return { op, values: v.values.map(serializeValue) };
      case 'lessProminent':
        return {
          op,
          value: serializeValue(v.value),
          background: serializeValue(v.background),
          factor: v.factor,
          transparency: v.transparency,
        };
      case 'ifDefinedThenElse':
        return { op, if: v.if, then: serializeValue(v.then), else: serializeValue(v.else) };
      case 'mix':
        return { op, color: serializeValue(v.color), with: serializeValue(v.with), ratio: v.ratio };
    }
  }
  throw new Error(`unexpected default colour value: ${JSON.stringify(v)}`);
}

const registry = getColorRegistry();
const colors = registry.getColors().slice().sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));

const dump = {};
for (const c of colors) {
  const d = c.defaults;
  if (isColorDefaults(d)) {
    dump[c.id] = {
      dark: serializeValue(d.dark),
      light: serializeValue(d.light),
      hcDark: serializeValue(d.hcDark),
      hcLight: serializeValue(d.hcLight),
    };
  } else {
    const s = serializeValue(d);
    dump[c.id] = { dark: s, light: s, hcDark: s, hcLight: s };
  }
}

mkdirSync(dirname(resolve(registryOut)), { recursive: true });
writeFileSync(resolve(registryOut), JSON.stringify(dump, null, 1) + '\n');

function loadThemeColors(file) {
  const json = parse(readFileSync(file, 'utf8'));
  const parent = json.include ? loadThemeColors(join(dirname(file), json.include)) : {};
  return { ...parent, ...(json.colors ?? {}) };
}

const THEMES = [
  { name: '2026-dark', type: 'dark', file: 'assets/extensions/theme-defaults/themes/2026-dark.json' },
  { name: 'dark_modern', type: 'dark', file: 'assets/extensions/theme-defaults/themes/dark_modern.json' },
  { name: '2026-light', type: 'light', file: 'assets/extensions/theme-defaults/themes/2026-light.json' },
  { name: 'hc_black', type: 'hcDark', file: 'assets/extensions/theme-defaults/themes/hc_black.json' },
  { name: 'monokai', type: 'dark', file: 'assets/extensions/theme-monokai/themes/monokai-color-theme.json' },
];

mkdirSync(resolve(goldensDir), { recursive: true });
for (const spec of THEMES) {
  const themeColors = loadThemeColors(resolve(repoRoot, spec.file));
  const theme = {
    type: spec.type,
    label: spec.name,
    getColor(id, useDefault) {
      const v = themeColors[id];
      if (v) return Color.fromHex(v);
      return useDefault !== false ? registry.resolveDefaultColor(id, this) : undefined;
    },
    defines(id) {
      return Object.hasOwn(themeColors, id);
    },
  };
  const resolved = {};
  for (const c of colors) {
    const val = theme.getColor(c.id);
    resolved[c.id] = val ? formatHexA(val) : null;
  }
  const outPath = join(resolve(goldensDir), `registry-${spec.name}.json`);
  writeFileSync(outPath, JSON.stringify(resolved, null, 1) + '\n');
}

console.log(`modules: ${modules.length} found, ${modules.length - failed.length} imported, ${failed.length} failed`);
if (failed.length) {
  for (const f of failed) console.warn(`  FAILED ${f.module}: ${f.error}`);
}
console.log(`dumped ${colors.length} colours -> ${registryOut} and ${THEMES.length} goldens -> ${goldensDir}`);
process.exit(0);
