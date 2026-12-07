// Usage:
//   node tools/golden/replace-pattern.mjs <code-oss dir> <out dir> [out file]
// Records Code-OSS's parseReplaceString(replace).buildReplaceString(match) for 200 cases
// covering $0-$12, $&, $$, \n, \t, \\, \u, \U, \l, \L, case-modifier combinations, optional
// groups, non-ASCII text and plain strings.
import { mkdirSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const [root, outDir, outName] = process.argv.slice(2);
if (!root || !outDir) {
  console.error('usage: replace-pattern.mjs <code-oss dir> <out dir> [out file]');
  process.exit(2);
}

const { parseReplaceString } = await import(
  pathToFileURL(resolve(root, 'out/vs/editor/contrib/find/browser/replacePattern.js')).href
);

// Hand-crafted edge cases covering every feature of VS Code's replace syntax.
// Every regex must also be valid in Rust's `regex` crate (no lookarounds/backrefs).
const curated = [
  // Plain strings
  ['foo', 'foo', 'bar'],
  ['foo', 'foo', ''],
  ['foo', 'foo', 'hello world'],
  ['foo', 'foo', 'tiếng việt 😀'],

  // $&, $0, $$, trailing $, unknown $
  ['foo', 'foo', '$&'],
  ['foo', 'foo', '[$&]'],
  ['foo', 'foo', '$0'],
  ['foo', 'foo', '[$0]'],
  ['foo', 'foo', '$$'],
  ['foo', 'foo', '$$$$'],
  ['foo', 'foo', '$$1'],
  ['foo', 'foo', '$$&'],
  ['foo', 'foo', '$$$1'],
  ['(foo)', 'foo', '$$$1'],
  ['foo', 'foo', '$'],
  ['foo', 'foo', 'a$'],
  ['foo', 'foo', '$a'],
  ['foo', 'foo', '$_'],
  ['foo', 'foo', '$`'],
  ['foo', 'foo', "$'"],
  ['(foo)', 'foo', '$01'],
  ['(foo)', 'foo', '$00'],
  ['(foo)', 'foo', '$9'],
  ['(foo)', 'foo', '$99'],

  // Escapes: \n, \t, \\, \r, unknown escapes, trailing \
  ['foo', 'foo', '\\n'],
  ['foo', 'foo', '\\t'],
  ['foo', 'foo', '\\\\'],
  ['foo', 'foo', '\\r'],
  ['foo', 'foo', 'a\\nb\\tc'],
  ['foo', 'foo', '\\\\n'],
  ['foo', 'foo', '\\\\t'],
  ['foo', 'foo', '\\\\\\n'],
  ['foo', 'foo', '\\a'],
  ['foo', 'foo', '\\x'],
  ['foo', 'foo', '\\$1'],
  ['(foo)', 'foo', '\\$1'],
  ['foo', 'foo', '\\'],
  ['foo', 'foo', 'abc\\'],
  ['foo', 'foo', '\\\\\\'],

  // Capture groups $1-$12
  ['(a)(b)(c)', 'abc', '$3$2$1'],
  ['(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)(k)(l)', 'abcdefghijkl', '$1-$2-$3-$4-$5-$6-$7-$8-$9-$10-$11-$12'],
  ['(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)(k)(l)', 'abcdefghijkl', '$12$11$10$9$8$7$6$5$4$3$2$1$0'],
  ['(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)(k)(l)', 'abcdefghijkl', '$10$11$12'],
  ['(a)(b)', 'ab', '$10'],
  ['(a)(b)', 'ab', '$12'],
  ['(a)(b)', 'ab', '$1a'],
  ['(a)(b)', 'ab', '$123'],
  ['(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)(k)(l)', 'abcdefghijkl', '$123'],
  ['(a)(b)?(c)', 'ac', '[$1][$2][$3]'],
  ['(a)(b)?(c)', 'abc', '[$1][$2][$3]'],
  ['(foo)|(bar)', 'bar', '$1-$2'],
  ['(foo)|(bar)', 'foo', '$1-$2'],
  ['(?P<name>\\w+)', 'hello', '$1'],

  // Case modifiers: \u, \U, \l, \L, \E
  ['(\\w+)', 'hello', '\\u$1'],
  ['(\\w+)', 'hello', '\\U$1'],
  ['(\\w+)', 'HELLO', '\\l$1'],
  ['(\\w+)', 'HELLO', '\\L$1'],
  ['(\\w+)', 'hELLO', '\\u$1'],
  ['(\\w+)', 'HeLLo', '\\l$1'],
  ['(\\w+)', 'hello', '\\u$&'],
  ['(\\w+)', 'hello', '\\U$&'],
  ['(\\w+)', 'HELLO', '\\l$&'],
  ['(\\w+)', 'HELLO', '\\L$&'],
  ['(\\w+)', 'hello', '\\u$0'],
  ['(\\w+)', 'hello', '\\U$0'],
  ['(\\w+) (\\w+)', 'hello WORLD', '\\u$1 \\l$2'],
  ['(\\w+) (\\w+)', 'hello WORLD', '\\U$1 \\L$2'],
  ['(\\w+)', 'hello', '\\u\\U$1'],
  ['(\\w+)', 'HELLO', '\\l\\L$1'],
  ['(\\w+)', 'hello', '\\U\\l$1'],
  ['(\\w+)', 'HELLO', '\\L\\u$1'],
  ['(\\w+)', 'HELLO', '\\u\\L$1'],
  ['(\\w+)', 'hello', '\\l\\U$1'],
  ['(\\w+)', 'hello', '\\uabc$1'],
  ['(\\w+)', 'hello', '\\u$1$1'],
  ['(\\w+)', 'hello', '\\U$1$1'],
  ['(\\w+)', 'hello', '\\uabc'],
  ['(\\w+)', 'hello', '\\Uabc'],
  ['(\\w+)', 'hello', '\\lABC'],
  ['(\\w+)', 'hello', '\\LABC'],
  ['(\\w+)', 'hello', '\\U$1\\E$1'],
  ['(\\w+)', 'HELLO', '\\L$1\\E$1'],
  ['(\\w+)', 'hello', '\\u'],
  ['(\\w+)', 'hello', '\\U'],
  ['(\\w+)', 'hello', '\\l'],
  ['(\\w+)', 'hello', '\\L'],
  ['(\\w+)', 'hello', '\\\\u$1'],
  ['(\\w+)', 'hello', '\\\\U$1'],
  ['(\\w+)', 'hello', '\\\\l$1'],
  ['(\\w+)', 'hello', '\\\\L$1'],
  ['(a)?(b)', 'b', '\\u$1\\U$2'],
  ['(a)?(b)', 'b', '\\l$1\\L$2'],
  ['(\\w+)', 'a', '\\u$1'],
  ['(\\w+)', 'A', '\\l$1'],
  ['(\\w+)', 'a', '\\U$1'],
  ['(\\w+)', 'A', '\\L$1'],

  // Non-ASCII case modifiers & surrogate pairs
  ['(.+)', 'tiếng việt', '\\u$1'],
  ['(.+)', 'tiếng việt', '\\U$1'],
  ['(.+)', 'TIẾNG VIỆT', '\\l$1'],
  ['(.+)', 'TIẾNG VIỆT', '\\L$1'],
  ['(.+)', 'đà nẵng', '\\u$1'],
  ['(.+)', 'ĐÀ NẴNG', '\\l$1'],
  ['(.+)', '😀abc', '\\u$1'],
  ['(.+)', '😀abc', '\\U$1'],
  ['(.+)', '😀ABC', '\\l$1'],
  ['(.+)', '😀ABC', '\\L$1'],

  // Case modifiers + escapes
  ['(\\w+)', 'hello', '\\u\\n$1'],
  ['(\\w+)', 'hello', '\\U\\t$1'],
  ['(\\w+)', 'hello', '\\u$$'],
  ['(\\w+)', 'hello', '\\U$$'],
  ['(\\w+)', 'hello', '\\u$99'],
  ['(\\w+)', 'hello', '\\U$99'],
  ['(\\w+)_(\\w+)', 'foo_bar', '$1\\u$2'],
  ['(\\w+)_(\\w+)_(\\w+)', 'one_two_three', '$1\\u$2\\u$3'],
  ['([A-Z])([a-z]+)', 'Hello', '\\l$1$2'],
  ['([a-z]+)([A-Z][a-z]+)', 'camelCase', '$1_\\l$2'],
  ['(\\w+)', 'hello', '\\u$1_\\U$1_\\l$1_\\L$1'],
];

// Deterministic PRNG to fill out to 200 cases with systematic combinations.
let seed = 0x51a7b3d1;
const rnd = n => {
  seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
  return seed % n;
};
const pick = a => a[rnd(a.length)];

const patterns = [
  ['(\\w+)', 'hello'],
  ['(\\w+)', 'WORLD'],
  ['(\\w+)', 'camelCase'],
  ['(\\w+)-(\\w+)', 'foo-bar'],
  ['(\\w+)_(\\w+)_(\\w+)', 'alpha_Beta_GAMMA'],
  ['(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)(k)(l)', 'aBcDeFgHiJkL'],
  ['(x)?(y)(z)?', 'y'],
  ['(x)?(y)(z)?', 'xyz'],
  ['(\\d+)\\.(\\d+)', '12.34'],
  ['(.+)', 'tiếng'],
];

const pieces = [
  '$0', '$1', '$2', '$3', '$10', '$11', '$12', '$99', '$&', '$$',
  '\\n', '\\t', '\\\\', '\\u', '\\U', '\\l', '\\L', '\\E', '\\x',
  'abc', 'XYZ', '_', '-', ' ', '0', '1', '$',
];

const cases = [];
const seen = new Set();

function addCase(regex, input, replace) {
  const key = `${regex}\u0000${input}\u0000${replace}`;
  if (seen.has(key)) return false;
  // Use JS RegExp without named-group syntax incompatible with JS (?P<...>)
  const jsRegex = regex.replace(/\(\?P<([^>]+)>/g, '(?<$1>');
  const re = new RegExp(jsRegex);
  const match = re.exec(input);
  if (!match || match[0] !== input) {
    throw new Error(`regex ${regex} did not match full input ${input}`);
  }
  const expected = parseReplaceString(replace).buildReplaceString(match);
  seen.add(key);
  cases.push({ regex: jsRegex, input, replace, expected });
  return true;
}

for (const [regex, input, replace] of curated) {
  addCase(regex, input, replace);
}

while (cases.length < 200) {
  const [regex, input] = pick(patterns);
  const n = 1 + rnd(4);
  let replace = '';
  for (let i = 0; i < n; i++) {
    replace += pick(pieces);
  }
  addCase(regex, input, replace);
}

mkdirSync(outDir, { recursive: true });
writeFileSync(resolve(outDir, outName ?? 'replace.json'), JSON.stringify(cases, null, 1) + '\n');
console.log(`wrote ${cases.length} cases`);
