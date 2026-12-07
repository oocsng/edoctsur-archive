// Usage:
//   node tools/golden/command-filter.mjs <code-oss dir> <out dir> [cases] [out file]
// Records Code-OSS's or(matchesBaseContiguousSubString, matchesWords) (the command palette's WORD_FILTER)
// on (filter, label) pairs drawn from edoctsur's COMMANDS labels: prefixes, word starts like "tog pan",
// substrings, typos and mixed case. Ranges are UTF-16 [start, end] pairs, or null on no match.
import { mkdirSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const [root, outDir, countArg, outName] = process.argv.slice(2);
if (!root || !outDir) {
  console.error('usage: command-filter.mjs <code-oss dir> <out dir> [cases] [out file]');
  process.exit(2);
}
const count = Number(countArg ?? 300);
const { or, matchesBaseContiguousSubString, matchesWords } = await import(
  pathToFileURL(resolve(root, 'out/vs/base/common/filters.js')).href
);
const wordFilter = or(matchesBaseContiguousSubString, matchesWords);

const labels = [
  'View: Toggle Primary Side Bar Visibility',
  'View: Toggle Panel Visibility',
  'View: Show Problems',
  'View: Show Explorer',
  'File: New Untitled Text File',
  'File: Open File...',
  'File: Open Folder...',
  'File: Save',
  'File: Save As...',
  'View: Close Editor',
  'Quit',
  'Show All Commands',
  'Go to File...',
  'Go to Line/Column...',
  'Select All',
  'Add Cursor Above',
  'Add Cursor Below',
  'Add Selection to Next Find Match',
  'Undo',
  'Redo',
  'Copy',
  'Cut',
  'Paste',
  'Trigger Suggest',
  'Trigger Parameter Hints',
  'Format Document',
  'Quick Fix...',
  'Rename Symbol',
  'Go to Definition',
  'Go to Implementations',
  'Go to References',
  'References: Find All References',
  // Extra labels covering camelCase, slashes, punctuation, digits and non-ASCII
  'Developer: Reload Window',
  'Git: CommitAll (Staged)',
  'Preferences: Open User Settings (JSON)',
  'Preferences: Open Keyboard Shortcuts (JSON)',
  'XMLHttpRequest: Get2DContext',
  'Tiếng Việt: Mở Tệp',
];

let seed = 0x51a7c3d9;
const rnd = n => {
  seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
  return seed % n;
};
const pick = a => a[rnd(a.length)];
const wordsOf = s => s.split(/[\s:./()-]+/).filter(Boolean);

const explicit = [
  ['tog pan', 'View: Toggle Panel Visibility'],
  ['vtpv', 'View: Toggle Panel Visibility'],
  ['toggle panel', 'View: Toggle Panel Visibility'],
  ['panel', 'View: Toggle Panel Visibility'],
  ['PAN', 'View: Toggle Panel Visibility'],
  ['SideBar', 'View: Toggle Primary Side Bar Visibility'],
  ['toggleside', 'View: Toggle Primary Side Bar Visibility'],
  ['open f', 'File: Open Folder...'],
  ['fof', 'File: Open Folder...'],
  ['gtd', 'Go to Definition'],
  ['gtlc', 'Go to Line/Column...'],
  ['line/col', 'Go to Line/Column...'],
  ['save as', 'File: Save As...'],
  ['', 'File: Save'],
  ['   ', 'File: Save'],
  ['save', 'File: Save'],
  ['SAVE', 'File: Save'],
  ['xyz', 'File: Save'],
  ['ref find', 'References: Find All References'],
  ['find ref', 'References: Find All References'],
  ['json', 'Preferences: Open User Settings (JSON)'],
  ['ousj', 'Preferences: Open User Settings (JSON)'],
  ['get2d', 'XMLHttpRequest: Get2DContext'],
  ['xmlreq', 'XMLHttpRequest: Get2DContext'],
  ['mở tệp', 'Tiếng Việt: Mở Tệp'],
  ['tv mt', 'Tiếng Việt: Mở Tệp'],
  ['format doc', 'Format Document'],
  ['fmt doc', 'Format Document'],
  ['add cur ab', 'Add Cursor Above'],
  ['next find', 'Add Selection to Next Find Match'],
];

const makers = [
  // Prefix of label
  s => s.slice(0, 1 + rnd(Math.min(10, s.length))),
  // Lowercase prefix
  s => s.slice(0, 1 + rnd(Math.min(8, s.length))).toLowerCase(),
  // Word starts joined by space (e.g. "tog pan")
  s => {
    const ws = wordsOf(s);
    const start = rnd(ws.length);
    const take = 1 + rnd(Math.min(3, ws.length - start));
    return ws.slice(start, start + take).map(w => [...w].slice(0, 1 + rnd(Math.min(4, [...w].length))).join('')).join(' ').toLowerCase();
  },
  // Word starts without spaces (e.g. "togpan", "vtpv")
  s => {
    const ws = wordsOf(s);
    const start = rnd(ws.length);
    const take = 1 + rnd(Math.min(4, ws.length - start));
    return ws.slice(start, start + take).map(w => [...w].slice(0, 1 + rnd(Math.min(3, [...w].length))).join('')).join('').toLowerCase();
  },
  // Contiguous substring
  s => {
    const cs = [...s];
    const start = rnd(cs.length);
    const len = 1 + rnd(Math.min(7, cs.length - start));
    return cs.slice(start, start + len).join('').toLowerCase();
  },
  // Mixed case contiguous substring
  s => {
    const cs = [...s];
    const start = rnd(cs.length);
    const len = 1 + rnd(Math.min(6, cs.length - start));
    return cs.slice(start, start + len).map((c, i) => (i % 2 === 0 ? c.toUpperCase() : c.toLowerCase())).join('');
  },
  // Typo (delete, insert or swap)
  s => {
    const ws = wordsOf(s);
    const w = pick(ws);
    const cs = [...w.toLowerCase()];
    const i = rnd(cs.length);
    switch (rnd(3)) {
      case 0: cs.splice(i, 1); break;
      case 1: cs.splice(i, 0, pick(['x', 'z', 'q'])); break;
      default: if (i + 1 < cs.length) [cs[i], cs[i + 1]] = [cs[i + 1], cs[i]];
    }
    return cs.join('');
  },
  // Non-contiguous word starts (skipping a word)
  s => {
    const ws = wordsOf(s);
    if (ws.length < 3) return ws[0].toLowerCase();
    const a = rnd(ws.length - 2);
    const b = a + 2 + rnd(ws.length - a - 2);
    return ([...ws[a]].slice(0, 2).join('') + ' ' + [...ws[b]].slice(0, 2).join('')).toLowerCase();
  },
];

const cases = [];
const seen = new Set();
const add = (word, target) => {
  const key = `${word}\u0000${target}`;
  if (seen.has(key)) return;
  seen.add(key);
  const res = wordFilter(word, target);
  cases.push({
    word,
    target,
    matches: res ? res.map(m => [m.start, m.end]) : null,
  });
};

for (const [w, t] of explicit) add(w, t);
while (cases.length < count) {
  const target = pick(labels);
  const src = rnd(6) === 0 ? pick(labels) : target;
  const word = makers[rnd(makers.length)](src);
  add(word, target);
}

mkdirSync(outDir, { recursive: true });
writeFileSync(resolve(outDir, outName ?? 'command_filter.json'), JSON.stringify(cases, null, 1) + '\n');
console.log(`wrote ${cases.length} cases (${cases.filter(c => c.matches !== null).length} matching)`);
