// Usage: node tools/golden/compare-names.mjs <code-oss dir> <out file>
// Sorts a fixed list of file names with Code-OSS's own compareFileNamesDefault (the Explorer's default order)
// and records the input order, the result and the collation locale it ran with.
import { mkdirSync, writeFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const [root, out] = process.argv.slice(2);
if (!root || !out) { console.error('usage: compare-names.mjs <code-oss dir> <out file>'); process.exit(2); }
const { compareFileNamesDefault } = await import(pathToFileURL(resolve(root, 'out/vs/base/common/comparers.js')).href);

const names = [
  'b.txt', 'a.txt', 'A.txt', 'B.txt', 'file10.txt', 'file2.txt', 'file1.txt', 'File3.TXT', '.gitignore', '.env', '_private', '_x',
  '__init__.py', 'readme.md', 'README.md', 'Readme.MD', 'Ti\u1ebfng.txt', 'tieng.txt', 'Vi\u1ec7t', 'viet', 'zebra', 'Zebra',
  '\u00e9mile', 'emile', '\u00c9mile', '\u00f1andu', 'nandu', '\u{1F980}.rs', '\u{1F600}.txt', 'a b.txt', 'a-b.txt', 'a_b.txt',
  'a.b.txt', 'ab.txt', '10.txt', '2.txt', '1.txt', '01.txt', '001.txt', 'a', 'a.', 'a..', 'LICENSE', 'Makefile', 'makefile',
  'package.json', 'Package.json', 'src', 'Src', '\u30c6\u30b9\u30c8.txt', '\u00e4.txt', 'z.txt', 'e\u0302\u0301.txt', 'e.txt',
];
const sorted = [...names].sort(compareFileNamesDefault);
mkdirSync(dirname(resolve(out)), { recursive: true });
writeFileSync(out, JSON.stringify({ locale: new Intl.Collator().resolvedOptions().locale, names, sorted }, null, 1) + '\n');
console.log(names.length, 'names, locale', new Intl.Collator().resolvedOptions().locale);
