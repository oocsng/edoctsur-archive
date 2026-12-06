// Usage: node tools/golden/semantic-scopes.mjs <code-oss dir> <out-dir-or-json>
// Imports Code-OSS's compiled token classification registry and dumps the default semantic
// token type/modifier -> TextMate scope fallback map and type super-types as JSON data.
import { mkdirSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const [rootArg, outArg] = process.argv.slice(2);
if (!rootArg || !outArg) {
  console.error('usage: node tools/golden/semantic-scopes.mjs <code-oss dir> <out-dir-or-json>');
  process.exit(2);
}

const vsDir = resolve(rootArg, 'out/vs');
const { getTokenClassificationRegistry } = await import(
  pathToFileURL(resolve(vsDir, 'platform/theme/common/tokenClassificationRegistry.js')).href
);

const registry = getTokenClassificationRegistry();

const superTypes = {};
for (const t of registry.getTokenTypes().slice().sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0))) {
  if (t.superType) {
    superTypes[t.id] = t.superType;
  }
}

const rules = registry.getTokenStylingDefaultRules().map(rule => ({
  selector: rule.selector.id,
  scopes: rule.defaults?.scopesToProbe ?? [],
}));

const outFile = outArg.endsWith('.json')
  ? resolve(outArg)
  : join(resolve(outArg), 'semantic-token-scopes.json');

mkdirSync(dirname(outFile), { recursive: true });
writeFileSync(outFile, JSON.stringify({ superTypes, rules }, null, 1) + '\n');
console.log(`dumped ${rules.length} default scope rules and ${Object.keys(superTypes).length} super-types -> ${outFile}`);
process.exit(0);
