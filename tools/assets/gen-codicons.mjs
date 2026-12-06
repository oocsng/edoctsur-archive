// Usage: node tools/assets/gen-codicons.mjs <code-oss dir> <out.json>
// Writes {"<codicon name>": <code point>} from Code-OSS's compiled codicon registry.
import { writeFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';
import { join, resolve } from 'node:path';

const [root, out] = process.argv.slice(2);
if (!root || !out) { console.error('usage: gen-codicons.mjs <code-oss dir> <out.json>'); process.exit(2); }
const base = pathToFileURL(resolve(root, 'out/vs/base/common') + '/').href;
await import(base + 'codiconsLibrary.js'); // registers every icon as a side effect
const { getCodiconFontCharacters } = await import(base + 'codiconsUtil.js');
const map = Object.fromEntries(Object.entries(getCodiconFontCharacters()).sort(([a], [b]) => a.localeCompare(b)));
writeFileSync(out, JSON.stringify(map, null, 1) + '\n');
console.log(Object.keys(map).length, 'icons ->', out);
