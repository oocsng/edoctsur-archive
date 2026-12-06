// Usage:
//   node --import ./tools/golden/css-hook.mjs tools/golden/brackets-guides.mjs <code-oss dir> <out dir>
// Drives Code-OSS's TextModel with real language configurations registered (no tokenizer, so every
// token kind is Other) and records bracket pairs, matchBracket, indent guides, and active indent
// guides for colorize fixtures. The Rust editor must reproduce them.
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const [root, outDir] = process.argv.slice(2);
if (!root || !outDir) {
  console.error('usage: brackets-guides.mjs <code-oss dir> <out dir>');
  process.exit(2);
}

await import(new URL('./dom-stub.mjs', import.meta.url).href);
const oss = p => import(pathToFileURL(resolve(root, 'out/vs', p)).href);
const { parse: parseJsonc } = await oss('base/common/json.js');
const { DisposableStore } = await oss('base/common/lifecycle.js');
const { createCodeEditorServices } = await oss('editor/test/browser/testCodeEditor.js');
const { instantiateTextModel } = await oss('editor/test/common/testTextModel.js');
const { ServiceCollection } = await oss('platform/instantiation/common/serviceCollection.js');
const { IStorageService, InMemoryStorageService } = await oss('platform/storage/common/storage.js');
const { ILanguageService } = await oss('editor/common/languages/language.js');
const { ILanguageConfigurationService } = await oss('editor/common/languages/languageConfigurationRegistry.js');
const { Position } = await oss('editor/common/core/position.js');

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
const extRoot = resolve(repoRoot, 'assets/extensions');
const fixtureRoot = resolve(repoRoot, 'crates/syntax/tests/golden/colorize/fixtures');

const FIXTURES = [
  { out: 'rust.json', language: 'rust', config: 'rust/language-configuration.json', fixture: 'test.rs', tabSize: 4 },
  { out: 'cpp.json', language: 'cpp', config: 'cpp/language-configuration.json', fixture: 'test.cpp', tabSize: 4 },
  { out: 'cpp_comment.json', language: 'cpp', config: 'cpp/language-configuration.json', fixture: 'test-80644.cpp', tabSize: 4 },
  { out: 'python.json', language: 'python', config: 'python/language-configuration.json', fixture: 'test.py', tabSize: 4 },
  { out: 'json.json', language: 'json', config: 'json/language-configuration.json', fixture: 'test.json', tabSize: 4 },
];

function toRangeArr(r) {
  return [r.startLineNumber - 1, r.startColumn - 1, r.endLineNumber - 1, r.endColumn - 1];
}

function runFixture(spec) {
  const rawCfg = parseJsonc(readFileSync(resolve(extRoot, spec.config), 'utf8'));
  const text = readFileSync(resolve(fixtureRoot, spec.fixture), 'utf8');

  const disposables = new DisposableStore();
  const services = new ServiceCollection([IStorageService, new InMemoryStorageService()]);
  const instantiationService = createCodeEditorServices(disposables, services);
  const languageService = instantiationService.get(ILanguageService);
  disposables.add(languageService.registerLanguage({ id: spec.language }));
  const langConfigService = instantiationService.get(ILanguageConfigurationService);
  // Register the declarative bracket/comment/pair fields and folding (offSide changes blank-line guides),
  // matching edoctsur_editor::LanguageConfig.
  disposables.add(langConfigService.register(spec.language, {
    comments: rawCfg.comments,
    brackets: rawCfg.brackets,
    colorizedBracketPairs: rawCfg.colorizedBracketPairs,
    folding: rawCfg.folding,
  }, 50));

  const model = disposables.add(instantiateTextModel(
    instantiationService,
    text,
    spec.language,
    { tabSize: spec.tabSize, indentSize: spec.tabSize, insertSpaces: true },
  ));

  const lineCount = model.getLineCount();

  // 1. All brackets across the document.
  const brackets = [];
  model.bracketPairs.getBracketsInRange(model.getFullModelRange()).iterate(b => {
    brackets.push({
      range: toRangeArr(b.range),
      nestingLevel: b.nestingLevel,
      isInvalid: b.isInvalid,
    });
    return true;
  });

  // 2. matchBracket at every bracket start & end, plus non-bracket positions.
  const posSeen = new Set();
  const positions = [];
  const addPos = (line, col) => {
    const key = `${line}:${col}`;
    if (posSeen.has(key)) return;
    posSeen.add(key);
    positions.push([line, col]);
  };
  for (const b of brackets) {
    addPos(b.range[0], b.range[1]);
    addPos(b.range[2], b.range[3]);
  }
  // Non-bracket probes: start, middle, end of several lines across the document.
  for (let l = 0; l < lineCount; l += Math.max(1, Math.floor(lineCount / 8))) {
    const len = model.getLineLength(l + 1);
    addPos(l, 0);
    addPos(l, Math.floor(len / 2));
    addPos(l, len);
  }
  positions.sort((a, b) => a[0] - b[0] || a[1] - b[1]);

  const matches = positions.map(([line, col]) => {
    const pair = model.bracketPairs.matchBracket(new Position(line + 1, col + 1));
    return {
      at: [line, col],
      pair: pair ? [toRangeArr(pair[0]), toRangeArr(pair[1])] : null,
    };
  });

  // 3. Indent guides for all lines.
  const guides = model.guides.getLinesIndentGuides(1, lineCount);

  // 4. Active indent guide for every line in the fixture (fixtures are <= 100 lines).
  const active_guides = [];
  for (let l = 1; l <= lineCount; l++) {
    const a = model.guides.getActiveIndentGuide(l, 1, lineCount);
    active_guides.push({
      cursor_line: l - 1,
      start_line: a.startLineNumber - 1,
      end_line: a.endLineNumber - 1,
      indent: a.indent,
    });
  }

  disposables.dispose();
  return {
    language: spec.language,
    config: spec.config,
    fixture: spec.fixture,
    tab_size: spec.tabSize,
    brackets,
    matches,
    guides,
    active_guides,
  };
}

mkdirSync(outDir, { recursive: true });
for (const spec of FIXTURES) {
  const data = runFixture(spec);
  writeFileSync(resolve(outDir, spec.out), JSON.stringify(data, null, 2) + '\n');
  console.log(spec.out, `${data.brackets.length} brackets, ${data.matches.length} matches, ${data.guides.length} lines`);
}
