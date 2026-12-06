// Usage: node tools/golden/font-styles.mjs <code-oss dir> <out file>
// Runs vscode-textmate + vscode-oniguruma from Code-OSS over all 109 colorize fixtures
// with the bundled 2026 Dark theme and records per-token fontStyle bits (non-zero only)
// aligned with the merged (text, scopes) tokens of crates/syntax/tests/golden/colorize/results/.
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const [rootArg, outArg] = process.argv.slice(2);
if (!rootArg || !outArg) {
  console.error('usage: font-styles.mjs <code-oss dir> <out file>');
  process.exit(2);
}

const root = resolve(rootArg);
const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
const req = createRequire(import.meta.url);
const tm = req(resolve(root, 'node_modules/vscode-textmate/release/main.js'));
const onig = req(resolve(root, 'node_modules/vscode-oniguruma/release/main.js'));

const oss = p => import(pathToFileURL(resolve(root, 'out/vs', p)).href);
const { LanguagesRegistry } = await oss('editor/common/services/languagesRegistry.js');
const { URI } = await oss('base/common/uri.js');
const { parse: parseJsonc } = await oss('base/common/json.js');

const wasmBin = readFileSync(resolve(root, 'node_modules/vscode-oniguruma/release/onig.wasm')).buffer;
await onig.loadWASM(wasmBin);

function readJson(path) {
  const raw = readFileSync(path, 'utf8');
  return JSON.parse(raw.startsWith('\ufeff') ? raw.slice(1) : raw);
}

function loadThemeMerged(themePath, depth = 0) {
  if (depth > 16) throw new Error(`theme include cycle at ${themePath}`);
  const data = parseJsonc(readFileSync(themePath, 'utf8'));
  let colors = {};
  let tokenColors = [];
  if (typeof data.include === 'string') {
    const parent = loadThemeMerged(resolve(dirname(themePath), data.include), depth + 1);
    colors = { ...parent.colors };
    tokenColors = [...parent.tokenColors];
  }
  if (data.colors && typeof data.colors === 'object') {
    Object.assign(colors, data.colors);
  }
  if (Array.isArray(data.tokenColors)) {
    tokenColors.push(...data.tokenColors);
  }
  return { colors, tokenColors };
}

function splitLines(content) {
  return content.split(/\r\n|\r|\n/);
}

// Register languages and grammars from assets/extensions.
const extRoot = resolve(repoRoot, 'assets/extensions');
const langReg = new LanguagesRegistry();
const grammarPathByScope = new Map();
const scopeByLanguage = new Map();
const injectionsByTarget = new Map();

for (const dir of readdirSync(extRoot).sort()) {
  const extDir = join(extRoot, dir);
  const pkgPath = join(extDir, 'package.json');
  if (!existsSync(pkgPath)) continue;
  const manifest = readJson(pkgPath);
  for (const lang of manifest.contributes?.languages || []) {
    langReg.registerLanguage(lang);
  }
  for (const g of manifest.contributes?.grammars || []) {
    if (!g.scopeName || !g.path) continue;
    const fullPath = resolve(extDir, g.path);
    grammarPathByScope.set(g.scopeName, fullPath);
    if (g.language) {
      scopeByLanguage.set(g.language, g.scopeName);
    }
    for (const target of g.injectTo || []) {
      let list = injectionsByTarget.get(target);
      if (!list) {
        list = [];
        injectionsByTarget.set(target, list);
      }
      list.push(g.scopeName);
    }
  }
}

const registry = new tm.Registry({
  onigLib: Promise.resolve({
    createOnigScanner: sources => new onig.OnigScanner(sources),
    createOnigString: str => new onig.OnigString(str),
  }),
  loadGrammar: async scopeName => {
    const p = grammarPathByScope.get(scopeName);
    if (!p || !existsSync(p)) return null;
    return tm.parseRawGrammar(readFileSync(p, 'utf8'), p);
  },
  getInjections: scopeName => {
    const out = [];
    const parts = scopeName.split('.');
    for (let i = 1; i <= parts.length; i++) {
      const prefix = parts.slice(0, i).join('.');
      const list = injectionsByTarget.get(prefix);
      if (list) out.push(...list);
    }
    return out;
  },
});

const themePath = resolve(extRoot, 'theme-defaults/themes/2026-dark.json');
const mergedTheme = loadThemeMerged(themePath);
const settings = [];
if (mergedTheme.colors['editor.foreground']) {
  settings.push({ settings: { foreground: mergedTheme.colors['editor.foreground'] } });
}
settings.push(...mergedTheme.tokenColors);
registry.setTheme({ settings });

const FONT_STYLE_MASK = 0b00000000000000000111100000000000;
const FONT_STYLE_OFFSET = 11;

function fontStyleAt(binTokens, offset) {
  let lo = 0;
  let hi = binTokens.length / 2 - 1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    const start = binTokens[mid * 2];
    const nextStart = mid * 2 + 2 < binTokens.length ? binTokens[mid * 2 + 2] : Infinity;
    if (offset < start) hi = mid - 1;
    else if (offset >= nextStart) lo = mid + 1;
    else return (binTokens[mid * 2 + 1] & FONT_STYLE_MASK) >>> FONT_STYLE_OFFSET;
  }
  return 0;
}

const fixturesDir = resolve(repoRoot, 'crates/syntax/tests/golden/colorize/fixtures');
const resultsDir = resolve(repoRoot, 'crates/syntax/tests/golden/colorize/results');
const fixtures = readdirSync(fixturesDir).sort();

const styledByFixture = {};
let totalTokens = 0;
let styledTokens = 0;

for (const fixture of fixtures) {
  const content = readFileSync(join(fixturesDir, fixture), 'utf8');
  const lines = splitLines(content);
  const firstLine = lines[0] ?? '';
  const guessed = langReg.guessLanguageIdByFilepathOrFirstLine(URI.file('/work/' + fixture), firstLine);
  const langId = !guessed.length || guessed[0] === 'unknown' ? 'plaintext' : guessed[0];
  const scopeName = scopeByLanguage.get(langId);
  if (!scopeName) {
    throw new Error(`${fixture}: no grammar scope for language ${langId}`);
  }
  const grammar = await registry.loadGrammar(scopeName);
  if (!grammar) {
    throw new Error(`${fixture}: failed to load grammar ${scopeName}`);
  }

  const flat = [];
  let state1 = tm.INITIAL;
  let state2 = tm.INITIAL;

  for (let lineIdx = 0; lineIdx < lines.length; lineIdx++) {
    const line = lines[lineIdx];
    const r1 = grammar.tokenizeLine(line, state1);
    const r2 = grammar.tokenizeLine2(line, state2);
    state1 = r1.ruleStack;
    state2 = r2.ruleStack;

    const lineTokens = [];
    for (const tok of r1.tokens) {
      const text = line.slice(tok.startIndex, tok.endIndex);
      if (text.length === 0) continue;
      const scopes = tok.scopes.join(' ');
      const style = fontStyleAt(r2.tokens, tok.startIndex);
      const prev = lineTokens[lineTokens.length - 1];
      if (prev && prev.scopes === scopes) {
        if (prev.style !== style) {
          throw new Error(`${fixture}:${lineIdx + 1}: same scopes had different fontStyle (${prev.style} vs ${style})`);
        }
        prev.text += text;
      } else {
        lineTokens.push({ line: lineIdx + 1, text, scopes, style });
      }
    }
    flat.push(...lineTokens);
  }

  // Cross-check against colorize-results so indices match 1:1.
  const resultName = fixture.replace('.', '_') + '.json';
  const expected = readJson(join(resultsDir, resultName));
  if (flat.length !== expected.length) {
    throw new Error(`${fixture}: token count mismatch vs ${resultName} (${flat.length} vs ${expected.length})`);
  }
  const entries = [];
  for (let i = 0; i < flat.length; i++) {
    if (flat[i].text !== expected[i].c || flat[i].scopes !== expected[i].t) {
      throw new Error(
        `${fixture} token #${i}: mismatch vs ${resultName}\n` +
        `  expected: ${JSON.stringify(expected[i].c)} / ${JSON.stringify(expected[i].t)}\n` +
        `  actual:   ${JSON.stringify(flat[i].text)} / ${JSON.stringify(flat[i].scopes)}`
      );
    }
    totalTokens++;
    if (flat[i].style !== 0) {
      styledTokens++;
      entries.push({ index: i, line: flat[i].line, text: flat[i].text, style: flat[i].style });
    }
  }
  if (entries.length > 0) {
    styledByFixture[fixture] = entries;
  }
}

const output = {
  theme: '2026-dark',
  fixtureCount: fixtures.length,
  totalTokens,
  styledTokens,
  styled: styledByFixture,
};

mkdirSync(dirname(resolve(outArg)), { recursive: true });
writeFileSync(resolve(outArg), JSON.stringify(output, null, 2) + '\n');
console.log(`${fixtures.length} fixtures, ${totalTokens} tokens, ${styledTokens} styled tokens -> ${outArg}`);
