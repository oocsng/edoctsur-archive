// Usage:
//   node tools/golden/quick-open.mjs <code-oss dir> <out dir> [cases] [out file]
// Lists tracked repo files once (`git ls-files`), stores them as `candidates`, and records Code-OSS's
// `prepareQuery` / `scoreItemFuzzy` / `compareItemsByFuzzyScore` top-20 rankings and match ranges
// for 150 queries (file-name prefixes, path fragments with `/` and `\`, camelCase humps, multi-word, typos).
import { execFileSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { dirname, resolve, sep } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const [root, outDir, countArg, outName] = process.argv.slice(2);
if (!root || !outDir) {
  console.error('usage: quick-open.mjs <code-oss dir> <out dir> [cases] [out file]');
  process.exit(2);
}
const count = Number(countArg ?? 150);

const { prepareQuery, scoreItemFuzzy, compareItemsByFuzzyScore } = await import(
  pathToFileURL(resolve(root, 'out/vs/base/common/fuzzyScorer.js')).href
);

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
const tracked = execFileSync('git', ['ls-files'], { cwd: repoRoot, encoding: 'utf8' })
  .split(/\r?\n/)
  .filter(Boolean)
  .sort();

const candidates = tracked.map(relPosix => {
  const parts = relPosix.split('/');
  const label = parts[parts.length - 1];
  const description = parts.length > 1 ? parts.slice(0, -1).join(sep) : '';
  const path = parts.join(sep);
  return { label, description, path };
});

const accessor = {
  getItemLabel: item => item.label,
  getItemDescription: item => item.description || undefined,
  getItemPath: item => item.path,
};

let seed = 0x7c3e9a15;
const rnd = n => {
  seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
  return seed % n;
};
const pick = a => a[rnd(a.length)];

const explicit = [
  'main.rs',
  'mod.rs',
  'Cargo.toml',
  'quick_input',
  'qi',
  'ed view',
  'editor view',
  'edview',
  'src/app.rs',
  'src\\app.rs',
  'workbench/quick',
  'workbench\\quick',
  'crates/editor/src/fuzzy',
  'editor/mod',
  'editor\\mod',
  'find widget',
  'wb mod',
  'json',
  'mjs',
  'golden',
  'README',
  'NOTICE',
  'settings',
  'keymap',
  'text_input',
  'ti',
  'lsp',
  'colorize',
  '2026',
  'nonexistent_xyz_file',
  'a/b/c/d/e/f',
  'Cargo',
  'CARGO',
  'App.rs',
  'quick input rs',
  'search walk',
  'walk.rs',
  'replace',
  'icons',
  'theme',
];

const humps = s => {
  const cs = [...s];
  return cs
    .filter((c, i) => i === 0 || (/[A-Z]/.test(c) && !/[A-Z]/.test(cs[i - 1])) || cs[i - 1] === '_' || cs[i - 1] === '-' || cs[i - 1] === '.')
    .join('');
};

const typo = s => {
  const cs = [...s];
  if (cs.length < 3) return s + 'z';
  const i = rnd(cs.length);
  switch (rnd(3)) {
    case 0: cs.splice(i, 1); break;
    case 1: cs.splice(i, 0, pick(['x', 'z', 'q'])); break;
    default: if (i + 1 < cs.length) [cs[i], cs[i + 1]] = [cs[i + 1], cs[i]];
  }
  return cs.join('');
};

const makers = [
  // file-name prefix
  c => c.label.slice(0, 1 + rnd(Math.min(8, c.label.length))),
  // file-name lowercase prefix
  c => c.label.slice(0, 1 + rnd(Math.min(6, c.label.length))).toLowerCase(),
  // path fragment with /
  c => {
    const parts = c.path.split(sep);
    if (parts.length < 2) return c.label;
    const dir = parts[parts.length - 2];
    return `${dir.slice(0, 1 + rnd(dir.length))}/${c.label.slice(0, 1 + rnd(c.label.length))}`;
  },
  // path fragment with \
  c => {
    const parts = c.path.split(sep);
    if (parts.length < 2) return c.label;
    const dir = parts[parts.length - 2];
    return `${dir.slice(0, 1 + rnd(dir.length))}\\${c.label.slice(0, 1 + rnd(c.label.length))}`;
  },
  // camelCase / snake_case humps
  c => humps(c.label).toLowerCase(),
  // multi-word (folder fragment + file fragment)
  c => {
    const parts = c.path.split(sep);
    if (parts.length < 2) return c.label.slice(0, 3);
    const dir = parts[rnd(parts.length - 1)];
    return `${dir.slice(0, 1 + rnd(Math.min(4, dir.length)))} ${c.label.slice(0, 1 + rnd(Math.min(5, c.label.length)))}`;
  },
  // extension / suffix
  c => {
    const dot = c.label.lastIndexOf('.');
    return dot >= 0 ? c.label.slice(dot) : c.label;
  },
  // typo
  c => typo(c.label),
  // uppercase
  c => c.label.slice(0, 1 + rnd(Math.min(6, c.label.length))).toUpperCase(),
];

const queries = [];
const seen = new Set();
const addQuery = q => {
  if (!q || seen.has(q)) return;
  seen.add(q);
  queries.push(q);
};
for (const q of explicit) addQuery(q);
while (queries.length < count) {
  const c = pick(candidates);
  const q = makers[rnd(makers.length)](c);
  addQuery(q);
}

const cases = queries.map(queryStr => {
  const query = prepareQuery(queryStr);
  const cache = Object.create(null);
  const matched = [];
  for (let idx = 0; idx < candidates.length; idx++) {
    const res = scoreItemFuzzy(candidates[idx], query, true, accessor, cache);
    if (res.score > 0) {
      matched.push({ idx, item: candidates[idx], res });
    }
  }
  matched.sort((a, b) => compareItemsByFuzzyScore(a.item, b.item, query, true, accessor, cache));
  const top = matched.slice(0, 20).map(({ idx, res }) => ({
    index: idx,
    score: res.score,
    labelMatch: (res.labelMatch ?? []).map(m => [m.start, m.end]),
    descriptionMatch: (res.descriptionMatch ?? []).map(m => [m.start, m.end]),
  }));
  return { query: queryStr, total: matched.length, top };
});

mkdirSync(outDir, { recursive: true });
const outFile = resolve(outDir, outName ?? 'quick_open.json');
writeFileSync(outFile, JSON.stringify({ sep, candidates, cases }, null, 1) + '\n');
console.log(`wrote ${cases.length} cases over ${candidates.length} candidates (${cases.filter(c => c.top.length > 0).length} matching)`);
