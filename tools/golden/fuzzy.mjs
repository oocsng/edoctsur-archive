// Usage:
//   node tools/golden/fuzzy.mjs <code-oss dir> <out dir> [cases] [out file]
// Records Code-OSS's fuzzyScore (the completion list's matcher) for patterns drawn from the identifiers of the
// colorize fixtures: prefixes, camelCase humps, subsequences and typos. The Rust fuzzy_score must reproduce
// every { score, matches } (matches: UTF-16 offsets of the matched word characters, ascending).
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const [root, outDir, countArg, outName] = process.argv.slice(2);
if (!root || !outDir) {
  console.error('usage: fuzzy.mjs <code-oss dir> <out dir> [cases] [out file]');
  process.exit(2);
}
const count = Number(countArg ?? 300);
const { fuzzyScore } = await import(pathToFileURL(resolve(root, 'out/vs/base/common/filters.js')).href);

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
const fixtureRoot = resolve(repoRoot, 'crates/syntax/tests/golden/colorize/fixtures');

// A fixed-seed generator keeps the output stable between runs.
let seed = 0x2f6e2b1;
const rnd = n => {
  seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
  return seed % n;
};
const pick = a => a[rnd(a.length)];
// Patterns are cut by code point: a lone surrogate half cannot be written to JSON.
const head = (w, n) => [...w].slice(0, n).join('');

const words = new Set();
for (const name of readdirSync(fixtureRoot).sort()) {
  const text = readFileSync(resolve(fixtureRoot, name), 'utf8');
  for (const m of text.matchAll(/[A-Za-z_][A-Za-z0-9_]{2,24}/g)) words.add(m[0]);
}
// A few words with separators, digits, non-ASCII letters and astral characters, which the fixtures lack.
for (const w of ['foo.bar', 'foo-bar_baz', 'Dżem_łódź', 'tiếng_việt', 'a☃bcd', 'XMLHttpRequest', 'getHTTPResponse', 'HTMLElement', 'snake_case_name', 'x1y2z3', ' spaced word']) words.add(w);
const list = [...words].sort();

const initials = w => [...w].filter((c, i) => i === 0 || /[A-Z]/.test(c) && !/[A-Z]/.test(w[i - 1]) || w[i - 1] === '_' || w[i - 1] === '.' || w[i - 1] === '-').join('');
const subsequence = w => {
  const cs = [...w];
  const keep = cs.filter(() => rnd(3) !== 0);
  return keep.length ? keep.join('') : cs[0];
};
const typo = w => {
  const cs = [...w];
  const i = rnd(cs.length);
  switch (rnd(3)) {
    case 0: cs.splice(i, 1); break;
    case 1: cs.splice(i, 0, pick(['x', 'z', 'q'])); break;
    default: if (i + 1 < cs.length) [cs[i], cs[i + 1]] = [cs[i + 1], cs[i]];
  }
  return cs.join('');
};
const makers = [
  w => head(w, 1 + rnd(4)),
  w => head(w, 1 + rnd([...w].length)),
  w => initials(w).toLowerCase(),
  w => initials(w),
  subsequence,
  w => subsequence(w).toUpperCase(),
  typo,
  w => w,
  w => w.toLowerCase(),
];

const cases = [];
const seen = new Set();
while (cases.length < count) {
  const word = pick(list);
  // one case in six pairs a pattern with an unrelated word, which mostly gives no match
  const pattern = makers[rnd(makers.length)](rnd(6) === 0 ? pick(list) : word);
  const weak = rnd(2) === 0;
  const key = [pattern, word, weak].join('\u0000');
  if (!pattern || seen.has(key)) continue;
  seen.add(key);
  const r = fuzzyScore(pattern, pattern.toLowerCase(), 0, word, word.toLowerCase(), 0, { firstMatchCanBeWeak: weak, boostFullMatch: true });
  cases.push(r ? { pattern, word, weak, score: r[0], matches: r.slice(2).sort((a, b) => a - b) } : { pattern, word, weak, score: null, matches: [] });
}

mkdirSync(outDir, { recursive: true });
writeFileSync(resolve(outDir, outName ?? 'fuzzy.json'), JSON.stringify(cases, null, 1) + '\n');
console.log(`wrote ${cases.length} cases (${cases.filter(c => c.score !== null).length} matching)`);
