// Usage:
//   node --import ./tools/golden/css-hook.mjs tools/golden/cursor.mjs <code-oss dir> <out dir>
//   node --import ./tools/golden/css-hook.mjs tools/golden/cursor.mjs --language <code-oss dir> <out dir>
// Drives Code-OSS's real editor model and cursor commands (compiled output) on fixed texts and records
// before/after selections (0-based line, UTF-16 column) and text. The Rust editor must reproduce them.
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const args = process.argv.slice(2);
const languageMode = args[0] === '--language';
const [root, outDir] = languageMode ? args.slice(1) : args;
if (!root || !outDir) { console.error('usage: cursor.mjs [--language] <code-oss dir> <out dir>'); process.exit(2); }
await import(new URL('./dom-stub.mjs', import.meta.url).href);
const oss = p => import(pathToFileURL(resolve(root, 'out/vs', p)).href);
const { CoreEditingCommands, CoreNavigationCommands } = await oss('editor/browser/coreCommands.js');
const W = await oss('editor/contrib/wordOperations/browser/wordOperations.js');
const M = await oss('editor/contrib/multicursor/browser/multicursor.js');
const { withTestCodeEditor, createCodeEditorServices, instantiateTestCodeEditor } = await oss('editor/test/browser/testCodeEditor.js');
const { instantiateTextModel } = await oss('editor/test/common/testTextModel.js');
const { Selection } = await oss('editor/common/core/selection.js');
const { ServiceCollection } = await oss('platform/instantiation/common/serviceCollection.js');
const { IStorageService, InMemoryStorageService } = await oss('platform/storage/common/storage.js');
const F = await oss('editor/contrib/find/browser/findController.js');

const TEXTS = {
  code: 'fn main() {\n    let x_1 = foo.bar(2, "s");\n}\n',
  unicode: 'Ti\u1ebfng Vi\u1ec7t \u{1F980} e\u0302\u0301x\n\tindented\n',
  lines: 'alpha beta\n\n    four spaces\n\tone tab\n  mixed\t tabs\nshort\n   \nlast line with more text here\nx\n',
  blank: '\n\n   \n',
  long: Array.from({ length: 30 }, (_, i) => ['word' + i, 'a.b', '(x,', 'y)', '__init__', '  ', '->'][i % 7]).join(' ') + ' tail_end;;',
};
const PAGE = 2;
const runEd = (editor, cmd) => editor.runCommand(cmd, null);
const nav = name => (e, vm) => CoreNavigationCommands[name].runCoreEditorCommand(vm, { source: 'keyboard' });
const sel = (name, select) => name + (select ? 'Select' : '');
const wordCmd = (cls, select) => e => runEd(e, new W[cls + (select ? 'Select' : '')]());

// Each runner: (editor, viewModel, options) => optional extra info
const RUN = {
  CursorLeft: (e, vm, o) => nav(sel('CursorLeft', o.select))(e, vm),
  CursorRight: (e, vm, o) => nav(sel('CursorRight', o.select))(e, vm),
  CursorUp: (e, vm, o) => nav(sel('CursorUp', o.select))(e, vm),
  CursorDown: (e, vm, o) => nav(sel('CursorDown', o.select))(e, vm),
  CursorWordStartLeft: (e, vm, o) => wordCmd('CursorWordStartLeft', o.select)(e),
  CursorWordEndRight: (e, vm, o) => wordCmd('CursorWordEndRight', o.select)(e),
  CursorHome: (e, vm, o) => nav(sel('CursorHome', o.select))(e, vm),
  CursorEnd: (e, vm, o) => nav(sel('CursorEnd', o.select))(e, vm),
  CursorTop: (e, vm, o) => nav(sel('CursorTop', o.select))(e, vm),
  CursorBottom: (e, vm, o) => nav(sel('CursorBottom', o.select))(e, vm),
  CursorPageUp: (e, vm, o) => nav(sel('CursorPageUp', o.select))(e, vm),
  CursorPageDown: (e, vm, o) => nav(sel('CursorPageDown', o.select))(e, vm),
  SelectAll: (e, vm) => nav('SelectAll')(e, vm),
  Type: (e, vm, o) => vm.type(o.arg, 'keyboard'),
  Paste: (e, vm, o) => vm.paste(o.arg, !!o.whole_line, o.per_cursor ?? undefined, 'keyboard'),
  DeleteLeft: e => runEd(e, CoreEditingCommands.DeleteLeft),
  DeleteRight: e => runEd(e, CoreEditingCommands.DeleteRight),
  DeleteWordLeft: e => runEd(e, new W.DeleteWordLeft()),
  DeleteWordRight: e => runEd(e, new W.DeleteWordRight()),
  Enter: (e, vm) => vm.type('\n', 'keyboard'),
  Tab: e => runEd(e, CoreEditingCommands.Tab),
  Outdent: e => runEd(e, CoreEditingCommands.Outdent),
  AddSelectionToNextFindMatch: e => e.runAction(new M.AddSelectionToNextFindMatchAction(), {}),
  InsertCursorAbove: e => new M.InsertCursorAbove().run(null, e, {}),
  InsertCursorBelow: e => new M.InsertCursorBelow().run(null, e, {}),
  RemoveSecondaryCursors: (e, vm) => nav('RemoveSecondaryCursors')(e, vm),
  Copy: (e, vm) => ({ clipboard: copyInfo(vm) }),
  Cut: (e, vm) => { const clipboard = copyInfo(vm); vm.cut('keyboard'); return { clipboard }; },
};
function copyInfo(vm) {
  const sels = vm.getSelections();
  return {
    text: vm.getPlainTextToCopy(sels, true, false).sourceText,
    per_cursor: sels.map(s => vm.getPlainTextToCopy([s], true, false).sourceText),
    whole_line: sels.length === 1 && sels[0].isEmpty(),
  };
}
const MOVES = ['CursorLeft', 'CursorRight', 'CursorUp', 'CursorDown', 'CursorWordStartLeft', 'CursorWordEndRight', 'CursorHome', 'CursorEnd', 'CursorTop', 'CursorBottom', 'CursorPageUp', 'CursorPageDown'];
const DENSE = new Set(['CursorUp', 'CursorDown', 'CursorLeft', 'CursorRight', 'DeleteLeft', 'DeleteRight', 'CursorWordStartLeft', 'CursorWordEndRight', 'DeleteWordLeft', 'DeleteWordRight']);
const WORD = new Set(['CursorWordStartLeft', 'CursorWordEndRight', 'DeleteWordLeft', 'DeleteWordRight']);
const EDITS = [['Type', 'a'], ['Type', '\u{1F980}'], ['Type', 'x y'], ['Paste', 'P'], ['Paste', 'p\nq'], ['Paste', 'whole line\n', { whole_line: true }],
  ['DeleteLeft'], ['DeleteRight'], ['DeleteWordLeft'], ['DeleteWordRight'], ['Enter'], ['Tab'], ['Outdent'], ['Cut']];
const OTHERS = ['SelectAll', 'InsertCursorAbove', 'InsertCursorBelow', 'RemoveSecondaryCursors', 'Copy'];

const lineLens = text => text.split('\n').map(l => l.length);
const stdCols = len => [...new Set([0, Math.floor(len / 2), len])];
const sc = (l, c) => [l, c, l, c]; // empty selection
function singles(text, dense) {
  return lineLens(text).flatMap((len, l) => (dense ? Array.from({ length: len + 1 }, (_, c) => c) : stdCols(len)).map(c => [sc(l, c)]));
}
function ranges(text) {
  const lens = lineLens(text);
  const out = [];
  lens.forEach((len, l) => {
    if (len >= 3) { out.push([[l, 0, l, 3]]); out.push([[l, Math.min(len, 5), l, 1]]); } // forward and backward
  });
  out.push([[0, Math.floor(lens[0] / 2), lens.length - 1, Math.min(1, lens.at(-1))]]);
  return out;
}
function doubles(text) {
  const lens = lineLens(text);
  const out = [];
  for (let l = 0; l + 1 < lens.length; l++) out.push([sc(l, lens[l]), sc(l + 1, Math.floor(lens[l + 1] / 2))]);
  out.push([sc(0, 0), sc(0, lens[0])]);
  if (lens.length > 1) out.push([[0, 0, 0, Math.min(2, lens[0])], [1, 0, 1, Math.min(2, lens[1])]]);
  return out;
}

function runCase(text, cmd, o, from) {
  let result;
  withTestCodeEditor(text, { serviceCollection: new ServiceCollection([IStorageService, new InMemoryStorageService()]) }, (editor, vm) => {
    editor.registerAndInstantiateContribution(F.CommonFindController.ID, F.CommonFindController);
    editor.registerAndInstantiateContribution(M.MultiCursorSelectionController.ID, M.MultiCursorSelectionController);
    editor.layout({ width: 800, height: 19 * (PAGE + 2) });
    vm.setSelections('t', from.map(([a, b, c, d]) => new Selection(a + 1, b + 1, c + 1, d + 1)));
    let extra = {};
    for (let i = 0; i < (o.repeat ?? 1); i++) extra = RUN[cmd](editor, vm, o) ?? {};
    const toArr = s => [s.selectionStartLineNumber - 1, s.selectionStartColumn - 1, s.positionLineNumber - 1, s.positionColumn - 1];
    const sorted = vm.getSelections().map(toArr).sort((x, y) => x[0] - y[0] || x[1] - y[1] || x[2] - y[2] || x[3] - y[3]);
    const primary = JSON.stringify(toArr(vm.getSelection()));
    result = { to: sorted, primary: sorted.findIndex(a => JSON.stringify(a) === primary), text_after: editor.getModel().getValue(), pageSize: vm.cursorConfig.pageSize, ...extra };
  });
  return result;
}

if (!languageMode) {
mkdirSync(outDir, { recursive: true });
for (const [name, text] of Object.entries(TEXTS)) {
  const cases = [];
  const add = (cmd, from, o = {}) => {
    const r = runCase(text, cmd, o, from);
    const c = { cmd, from };
    if (MOVES.includes(cmd)) c.select = !!o.select;
    if (o.arg !== undefined) c.arg = o.arg;
    if (o.repeat) c.repeat = o.repeat;
    if (o.per_cursor) c.per_cursor = o.per_cursor;
    if (o.whole_line) c.whole_line = true;
    if (cmd === 'CursorPageUp' || cmd === 'CursorPageDown') c.page = r.pageSize;
    c.to = r.to; c.primary = r.primary;
    c.text_after = r.text_after === text ? null : r.text_after;
    if (r.clipboard) c.clipboard = r.clipboard;
    cases.push(c);
  };
  const std = [...singles(text, false), ...ranges(text), ...doubles(text)];
  const dense = singles(text, true);
  for (const cmd of MOVES) for (const select of [false, true]) {
    for (const from of std) add(cmd, from, { select });
    if (DENSE.has(cmd) && (name === 'unicode' || (name !== 'lines' && WORD.has(cmd)))) for (const from of dense) add(cmd, from, { select });
  }
  for (const [cmd, arg, extra] of EDITS) {
    for (const from of std) {
      if (cmd === 'Paste' && from.length === 2 && !extra) add(cmd, from, { arg: 'a\nb', per_cursor: ['a', 'b'] });
      add(cmd, from, { arg, ...extra });
    }
    if (DENSE.has(cmd) && (name === 'unicode' || (name !== 'lines' && WORD.has(cmd)))) for (const d of dense) add(cmd, d, { arg });
  }
  for (const cmd of OTHERS) for (const from of std) add(cmd, from);
  for (const repeat of [1, 2, 3]) for (const from of std) add('AddSelectionToNextFindMatch', from, { repeat });
  writeFileSync(resolve(outDir, name + '.json'), JSON.stringify({ text, cases }) + '\n');
  console.log(name, cases.length, 'cases');
}
} else {
  await runLanguageMode();
}

async function runLanguageMode() {
  const { parse: parseJsonc } = await oss('base/common/json.js');
  const { DisposableStore } = await oss('base/common/lifecycle.js');
  const { IndentAction } = await oss('editor/common/languages/languageConfiguration.js');
  const { ILanguageConfigurationService } = await oss('editor/common/languages/languageConfigurationRegistry.js');
  const { ILanguageService } = await oss('editor/common/languages/language.js');
  const { TokenizationRegistry, EncodedTokenizationResult } = await oss('editor/common/languages.js');
  const { MetadataConsts, StandardTokenType } = await oss('editor/common/encodedTokenAttributes.js');
  const { EditorExtensionsRegistry } = await oss('editor/browser/editorExtensions.js');
  await oss('editor/contrib/comment/browser/comment.js');

  const actions = EditorExtensionsRegistry.getEditorActions();
  const toggleLineCommentAction = actions.find(a => a.id === 'editor.action.commentLine');
  const toggleBlockCommentAction = actions.find(a => a.id === 'editor.action.blockComment');
  if (!toggleLineCommentAction || !toggleBlockCommentAction) {
    throw new Error('comment actions not registered');
  }

  const extRoot = resolve(dirname(fileURLToPath(import.meta.url)), '../../assets/extensions');
  const LANG_CONFIG_PATHS = {
    rust: 'rust/language-configuration.json',
    cpp: 'cpp/language-configuration.json',
    python: 'python/language-configuration.json',
    typescript: 'typescript-basics/language-configuration.json',
    json: 'json/language-configuration.json',
  };

  function parseRegex(v) {
    if (typeof v === 'string') return new RegExp(v, '');
    if (v && typeof v === 'object' && typeof v.pattern === 'string') return new RegExp(v.pattern, v.flags || '');
    return undefined;
  }

  function toLanguageConfiguration(raw) {
    const indentMap = { none: IndentAction.None, indent: IndentAction.Indent, indentOutdent: IndentAction.IndentOutdent, outdent: IndentAction.Outdent };
    const autoClosingPairs = raw.autoClosingPairs?.map(p => Array.isArray(p)
      ? { open: p[0], close: p[1] }
      : { open: p.open, close: p.close, notIn: p.notIn, beforeText: p.beforeText ? parseRegex(p.beforeText) : undefined });
    const surroundingPairs = raw.surroundingPairs?.map(p => Array.isArray(p) ? { open: p[0], close: p[1] } : { open: p.open, close: p.close });
    const indentationRules = raw.indentationRules ? {
      increaseIndentPattern: parseRegex(raw.indentationRules.increaseIndentPattern),
      decreaseIndentPattern: parseRegex(raw.indentationRules.decreaseIndentPattern),
      indentNextLinePattern: raw.indentationRules.indentNextLinePattern ? parseRegex(raw.indentationRules.indentNextLinePattern) : undefined,
      unIndentedLinePattern: raw.indentationRules.unIndentedLinePattern ? parseRegex(raw.indentationRules.unIndentedLinePattern) : undefined,
    } : undefined;
    const onEnterRules = raw.onEnterRules?.map(r => ({
      beforeText: parseRegex(r.beforeText),
      afterText: r.afterText ? parseRegex(r.afterText) : undefined,
      previousLineText: r.previousLineText ? parseRegex(r.previousLineText) : undefined,
      action: {
        indentAction: indentMap[r.action.indent],
        appendText: r.action.appendText,
        removeText: r.action.removeText,
      },
    }));
    return {
      comments: raw.comments,
      brackets: raw.brackets,
      autoClosingPairs,
      surroundingPairs,
      colorizedBracketPairs: raw.colorizedBracketPairs,
      autoCloseBefore: raw.autoCloseBefore,
      wordPattern: raw.wordPattern ? parseRegex(raw.wordPattern) : undefined,
      indentationRules,
      onEnterRules,
    };
  }

  const LANG_RUN = {
    ...RUN,
    ToggleLineComment: e => e.runAction(toggleLineCommentAction, {}),
    ToggleBlockComment: e => e.runAction(toggleBlockCommentAction, {}),
    CompositionType: (e, vm, o) => {
      vm.startComposition();
      vm.compositionType(o.arg, o.replace_prev ?? 0, 0, 0, 'keyboard');
      vm.endComposition('keyboard');
    },
  };

  const KIND_MAP = { other: StandardTokenType.Other, comment: StandardTokenType.Comment, string: StandardTokenType.String, regex: StandardTokenType.RegEx };

  class LineState {
    constructor(line) { this.line = line; }
    clone() { return new LineState(this.line); }
    equals(other) { return other instanceof LineState && other.line === this.line; }
  }

  function buildLineTokens(lineIdx, lineText, kinds, encodedLangId) {
    const len = lineText.length;
    const ranges = (kinds || []).filter(k => k.line === lineIdx).sort((a, b) => a.start - b.start);
    const spans = [];
    let pos = 0;
    for (const r of ranges) {
      const s = Math.max(pos, Math.min(r.start, len));
      const e = Math.max(s, Math.min(r.end, len));
      if (s > pos) spans.push([pos, StandardTokenType.Other]);
      if (e > s) spans.push([s, KIND_MAP[r.kind]]);
      pos = Math.max(pos, e);
    }
    if (pos < len || spans.length === 0) spans.push([pos, StandardTokenType.Other]);
    const arr = new Uint32Array(spans.length * 2);
    for (let i = 0; i < spans.length; i++) {
      arr[i * 2] = spans[i][0];
      arr[i * 2 + 1] = ((spans[i][1] << MetadataConsts.TOKEN_TYPE_OFFSET) | encodedLangId) >>> 0;
    }
    return arr;
  }

  function runLangCase(langId, config, spec) {
    const disposables = new DisposableStore();
    const services = new ServiceCollection([IStorageService, new InMemoryStorageService()]);
    const instantiationService = createCodeEditorServices(disposables, services);
    const languageService = instantiationService.get(ILanguageService);
    disposables.add(languageService.registerLanguage({ id: langId }));
    const langConfigService = instantiationService.get(ILanguageConfigurationService);
    disposables.add(langConfigService.register(langId, config, 50));

    if (spec.kinds && spec.kinds.length > 0) {
      const encodedLangId = languageService.languageIdCodec.encodeLanguageId(langId);
      disposables.add(TokenizationRegistry.register(langId, {
        getInitialState: () => new LineState(0),
        tokenize: () => { throw new Error('unused'); },
        tokenizeEncoded: (line, _hasEOL, state) => new EncodedTokenizationResult(
          buildLineTokens(state.line, line, spec.kinds, encodedLangId),
          null,
          new LineState(state.line + 1),
        ),
      }));
    }

    const model = disposables.add(instantiateTextModel(instantiationService, spec.text, langId, { tabSize: 4, indentSize: 4, insertSpaces: true }));
    if (spec.kinds && spec.kinds.length > 0) {
      model.tokenization.forceTokenization(model.getLineCount());
    }
    const editor = disposables.add(instantiateTestCodeEditor(instantiationService, model, {
      autoClosingBrackets: 'languageDefined',
      autoClosingQuotes: 'languageDefined',
      autoClosingOvertype: 'auto',
      autoClosingDelete: 'auto',
      autoSurround: 'languageDefined',
      autoIndent: 'full',
    }));
    const vm = editor.getViewModel();
    vm.setHasFocus(true);
    vm.setSelections('t', spec.from.map(([a, b, c, d]) => new Selection(a + 1, b + 1, c + 1, d + 1)));

    for (const step of spec.steps) {
      LANG_RUN[step.cmd](editor, vm, step);
    }

    const toArr = s => [s.selectionStartLineNumber - 1, s.selectionStartColumn - 1, s.positionLineNumber - 1, s.positionColumn - 1];
    const sorted = vm.getSelections().map(toArr).sort((x, y) => x[0] - y[0] || x[1] - y[1] || x[2] - y[2] || x[3] - y[3]);
    const primary = JSON.stringify(toArr(vm.getSelection()));
    const text_after = model.getValue();
    disposables.dispose();
    const out = {
      name: spec.name,
      text: spec.text,
      from: spec.from,
      steps: spec.steps,
      to: sorted,
      primary: sorted.findIndex(a => JSON.stringify(a) === primary),
      text_after,
    };
    if (spec.kinds && spec.kinds.length > 0) out.kinds = spec.kinds;
    return out;
  }

  const step = (cmd, arg, extra) => ({ cmd, ...(arg !== undefined ? { arg } : {}), ...(extra || {}) });
  const ty = s => step('Type', s);
  const enter = () => step('Enter');
  const bs = () => step('DeleteLeft');
  const left = () => step('CursorLeft', undefined, { select: false });
  const right = () => step('CursorRight', undefined, { select: false });
  const lineComment = () => step('ToggleLineComment');
  const blockComment = () => step('ToggleBlockComment');
  const ime = (text, replace_prev) => step('CompositionType', text, { replace_prev });
  const kind = (line, start, end, k) => ({ line, start, end, kind: k });
  const mk = (name, text, from, steps, kinds) => ({ name, text, from, steps, ...(kinds ? { kinds } : {}) });

  // Helper to generate auto-close tests for a single-char or multi-char pair before word, whitespace, punctuation, EOL
  function pairContexts(prefix, open, close, contexts) {
    const out = [];
    for (const [label, before, after] of contexts) {
      const text = before + after;
      const col = before.length;
      const steps = open.length === 1 ? [ty(open)] : open.split('').map(ty);
      out.push(mk(`${prefix}_${label}`, text, [sc(0, col)], steps));
    }
    return out;
  }

  const STD_CTX = [
    ['eol', '', ''],
    ['before_ws', '', ' x'],
    ['before_word', '', 'foo'],
    ['before_close', '', ')'],
    ['before_semi', '', ';'],
    ['after_word_eol', 'foo', ''],
  ];

  const CASES = {
    rust: [
      // Auto-close pairs: {}, [], (), ""
      ...pairContexts('ac_brace', '{', '}', STD_CTX),
      ...pairContexts('ac_bracket', '[', ']', STD_CTX),
      ...pairContexts('ac_paren', '(', ')', STD_CTX),
      ...pairContexts('ac_dquote', '"', '"', STD_CTX),
      mk('ac_squote_not_pair', '', [sc(0, 0)], [ty("'")]),
      mk('ac_multicursor_paren', 'a\nb', [sc(0, 1), sc(1, 1)], [ty('(')]),

      // Overtype
      mk('overtype_auto_paren', '', [sc(0, 0)], [ty('('), ty(')')]),
      mk('overtype_auto_paren_after_inner', '', [sc(0, 0)], [ty('('), ty('x'), ty(')')]),
      mk('overtype_user_paren', '()', [sc(0, 1)], [ty(')')]),
      mk('overtype_auto_brace', '', [sc(0, 0)], [ty('{'), ty('}')]),
      mk('overtype_user_brace', '{}', [sc(0, 1)], [ty('}')]),
      mk('overtype_auto_dquote', '', [sc(0, 0)], [ty('"'), ty('"')]),
      mk('overtype_user_dquote', '""', [sc(0, 1)], [ty('"')]),
      mk('overtype_nested_parens', '', [sc(0, 0)], [ty('('), ty('('), ty(')'), ty(')')]),
      mk('overtype_after_move_away_and_back', '', [sc(0, 0)], [ty('('), left(), right(), ty(')')]),
      mk('overtype_after_move_past', '', [sc(0, 0)], [ty('('), right(), ty(')')]),

      // Auto-closing delete
      mk('del_auto_paren', '', [sc(0, 0)], [ty('('), bs()]),
      mk('del_auto_bracket', '', [sc(0, 0)], [ty('['), bs()]),
      mk('del_auto_brace', '', [sc(0, 0)], [ty('{'), bs()]),
      mk('del_auto_dquote', '', [sc(0, 0)], [ty('"'), bs()]),
      mk('del_user_paren', '()', [sc(0, 1)], [bs()]),
      mk('del_user_dquote', '""', [sc(0, 1)], [bs()]),
      mk('del_auto_after_inner_del', '', [sc(0, 0)], [ty('('), ty('a'), bs(), bs()]),
      mk('del_auto_nested', '', [sc(0, 0)], [ty('('), ty('('), bs(), bs()]),
      mk('del_auto_multicursor', 'a\nb', [sc(0, 1), sc(1, 1)], [ty('('), bs()]),

      // Auto-surround
      mk('surround_paren_fwd', 'hello', [[0, 0, 0, 5]], [ty('(')]),
      mk('surround_paren_bwd', 'hello', [[0, 5, 0, 0]], [ty('(')]),
      mk('surround_brace', 'hello', [[0, 1, 0, 4]], [ty('{')]),
      mk('surround_bracket', 'hello', [[0, 0, 0, 5]], [ty('[')]),
      mk('surround_dquote', 'hello', [[0, 0, 0, 5]], [ty('"')]),
      mk('surround_angle', 'T', [[0, 0, 0, 1]], [ty('<')]),
      mk('surround_squote_not_pair', 'hello', [[0, 0, 0, 5]], [ty("'")]),
      mk('surround_close_replaces', 'hello', [[0, 0, 0, 5]], [ty(')')]),
      mk('surround_letter_replaces', 'hello', [[0, 0, 0, 5]], [ty('x')]),
      mk('surround_multiline', 'foo\nbar', [[0, 0, 1, 3]], [ty('(')]),
      mk('surround_multicursor', 'foo\nbar', [[0, 0, 0, 3], [1, 0, 1, 3]], [ty('[')]),

      // Enter & indent
      mk('enter_between_braces', 'fn main() {}', [sc(0, 11)], [enter()]),
      mk('enter_between_braces_indented', '    if x {}', [sc(0, 10)], [enter()]),
      mk('enter_between_parens', 'foo()', [sc(0, 4)], [enter()]),
      mk('enter_between_brackets', 'let a = [];', [sc(0, 9)], [enter()]),
      mk('enter_after_open_brace', 'fn main() {', [sc(0, 11)], [enter()]),
      mk('enter_after_open_brace_indented', '    if x {', [sc(0, 10)], [enter()]),
      mk('enter_inside_line_comment', '// hello world', [sc(0, 8)], [enter()]),
      mk('enter_eol_line_comment', '// hello', [sc(0, 8)], [enter()]),
      mk('enter_after_decrease_line', 'fn f() {\n    x();\n    }', [sc(2, 5)], [enter()]),
      mk('type_close_brace_dedents', 'fn f() {\n    ', [sc(1, 4)], [ty('}')]),
      mk('type_close_paren_dedents', 'foo(\n    ', [sc(1, 4)], [ty(')')]),

      // Comments
      mk('line_comment_single', 'let x = 1;', [sc(0, 3)], [lineComment()]),
      mk('line_comment_indented', '    let x = 1;', [sc(0, 6)], [lineComment()]),
      mk('line_comment_uncomment', '    // let x = 1;', [sc(0, 6)], [lineComment()]),
      mk('line_comment_uncomment_no_space', '    //let x = 1;', [sc(0, 6)], [lineComment()]),
      mk('line_comment_empty_line', '', [sc(0, 0)], [lineComment()]),
      mk('line_comment_multi_lines', 'fn a() {\n    let x = 1;\n    let y = 2;\n}', [[1, 2, 2, 10]], [lineComment()]),
      mk('line_comment_multi_mixed_indent', '    let x = 1;\n        let y = 2;\n\n    let z = 3;', [[0, 0, 3, 5]], [lineComment()]),
      mk('line_comment_multi_partial', '    // let x = 1;\n    let y = 2;', [[0, 0, 1, 5]], [lineComment()]),
      mk('line_comment_multi_all_commented', '    // let x = 1;\n    // let y = 2;', [[0, 0, 1, 5]], [lineComment()]),
      mk('line_comment_sel_ends_col0', 'let a = 1;\nlet b = 2;\nlet c = 3;', [[0, 0, 2, 0]], [lineComment()]),
      mk('line_comment_multicursor_same_line', 'let a = 1;', [sc(0, 1), sc(0, 5)], [lineComment()]),
      mk('block_comment_empty', 'let x = 1;', [sc(0, 4)], [blockComment()]),
      mk('block_comment_word', 'let x = 1;', [[0, 4, 0, 5]], [blockComment()]),
      mk('block_comment_uncomment', 'let /* x */ = 1;', [[0, 4, 0, 11]], [blockComment()]),
      mk('block_comment_uncomment_tight', 'let /*x*/ = 1;', [[0, 4, 0, 9]], [blockComment()]),
      mk('block_comment_multiline', 'let x = 1;\nlet y = 2;', [[0, 4, 1, 5]], [blockComment()]),
      mk('block_comment_toggle_twice', 'let x = 1;', [[0, 4, 0, 5]], [blockComment(), blockComment()]),

      // notIn contexts (with kinds)
      mk('notin_dquote_in_string', 'let s = "hello";', [sc(0, 11)], [ty('"')], [kind(0, 8, 15, 'string')]),
      mk('notin_dquote_in_comment', '// say ', [sc(0, 7)], [ty('"')], [kind(0, 0, 7, 'comment')]),
      mk('notin_paren_in_string', 'let s = "hello";', [sc(0, 14)], [ty('(')], [kind(0, 8, 15, 'string')]),

      // CompositionType (IME)
      mk('composition_multicursor_ime', 'a\nb\nc', [sc(0, 1), sc(1, 1), sc(2, 1)], [ime('\u00ea', 0), ime('\u1ebf', 1)]),
      mk('composition_three_empty_lines', '\n\n', [sc(0, 0), sc(1, 0), sc(2, 0)], [ime('\u00ea', 0), ime('\u1ebf', 1)]),
      mk('composition_single_telex', 't', [sc(0, 1)], [ime('e', 0), ime('\u00ea', 1), ime('\u1ebf', 1)]),
    ],

    cpp: [
      ...pairContexts('ac_squote', "'", "'", STD_CTX),
      ...pairContexts('ac_dquote', '"', '"', STD_CTX),
      mk('ac_block_comment_eol', '', [sc(0, 0)], [ty('/'), ty('*')]),
      mk('ac_block_comment_before_word', 'foo', [sc(0, 0)], [ty('/'), ty('*')]),
      mk('ac_doc_comment_eol', '/* */', [sc(0, 2)], [ty('*')]),
      mk('ac_doc_comment_fresh', '', [sc(0, 0)], [ty('/'), ty('*'), ty('*')]),
      mk('overtype_squote', '', [sc(0, 0)], [ty("'"), ty("'")]),
      mk('overtype_user_squote', "''", [sc(0, 1)], [ty("'")]),
      mk('del_auto_squote', '', [sc(0, 0)], [ty("'"), bs()]),
      mk('del_auto_block_comment', '', [sc(0, 0)], [ty('/'), ty('*'), bs()]),
      mk('surround_squote', 'abc', [[0, 0, 0, 3]], [ty("'")]),
      mk('surround_angle', 'int', [[0, 0, 0, 3]], [ty('<')]),
      mk('enter_between_braces', 'void f() {}', [sc(0, 10)], [enter()]),
      mk('enter_single_line_if_outdent', 'if (x)\n    foo();', [sc(1, 10)], [enter()]),
      mk('enter_single_line_else_outdent', 'else\n    bar();', [sc(1, 10)], [enter()]),
      mk('enter_single_line_if_with_brace_no_outdent', 'if (x)\n    {', [sc(1, 5)], [enter()]),
      mk('enter_inside_line_comment', '// first second', [sc(0, 9)], [enter()]),
      mk('type_close_bracket_dedents', 'int a[] = [\n    ', [sc(1, 4)], [ty(']')]),
      mk('notin_squote_in_string', 'const char* s = "it";', [sc(0, 19)], [ty("'")], [kind(0, 16, 20, 'string')]),
      mk('notin_squote_in_comment', '// don', [sc(0, 6)], [ty("'")], [kind(0, 0, 6, 'comment')]),
      mk('notin_dquote_in_string', 'const char* s = "hi";', [sc(0, 19)], [ty('"')], [kind(0, 16, 20, 'string')]),
      mk('notin_block_comment_in_string', 'const char* s = "/";', [sc(0, 18)], [ty('*')], [kind(0, 16, 19, 'string')]),
      mk('notin_block_comment_in_comment', '// /', [sc(0, 4)], [ty('*')], [kind(0, 0, 4, 'comment')]),
      mk('line_comment_toggle', 'int x = 1;', [sc(0, 0)], [lineComment()]),
      mk('block_comment_toggle', 'int x = 1;', [[0, 4, 0, 9]], [blockComment()]),
    ],

    python: [
      ...pairContexts('ac_squote', "'", "'", STD_CTX),
      ...pairContexts('ac_dquote', '"', '"', STD_CTX),
      ...pairContexts('ac_backtick', '`', '`', [['eol', '', ''], ['before_ws', '', ' x']]),
      mk('ac_fstring_dquote', 'f', [sc(0, 1)], [ty('"')]),
      mk('ac_rstring_squote', 'r', [sc(0, 1)], [ty("'")]),
      mk('ac_bstring_dquote', 'b', [sc(0, 1)], [ty('"')]),
      mk('ac_fstring_after_ident', 'af', [sc(0, 2)], [ty('"')]),
      mk('ac_triple_dquote', '""', [sc(0, 2)], [ty('"')]),
      mk('overtype_squote', '', [sc(0, 0)], [ty("'"), ty("'")]),
      mk('del_auto_squote', '', [sc(0, 0)], [ty("'"), bs()]),
      mk('del_auto_fstring', 'f', [sc(0, 1)], [ty('"'), bs()]),
      mk('surround_squote', 'hello', [[0, 0, 0, 5]], [ty("'")]),
      mk('surround_backtick', 'hello', [[0, 0, 0, 5]], [ty('`')]),
      mk('enter_after_def_colon', 'def foo():', [sc(0, 10)], [enter()]),
      mk('enter_after_if_colon_indented', '    if x > 0:', [sc(0, 13)], [enter()]),
      mk('enter_after_class_colon', 'class Foo(Bar):', [sc(0, 15)], [enter()]),
      mk('enter_after_else_colon', '    else:', [sc(0, 9)], [enter()]),
      mk('enter_after_async_def_colon', 'async def run():', [sc(0, 16)], [enter()]),
      mk('enter_after_non_block_colon', 'x: int', [sc(0, 6)], [enter()]),
      mk('enter_between_braces', 'd = {}', [sc(0, 5)], [enter()]),
      mk('enter_between_brackets', 'a = []', [sc(0, 5)], [enter()]),
      mk('line_comment_single', 'x = 1', [sc(0, 2)], [lineComment()]),
      mk('line_comment_uncomment', '    # x = 1', [sc(0, 5)], [lineComment()]),
      mk('line_comment_multi', 'def f():\n    x = 1\n    y = 2', [[1, 0, 2, 5]], [lineComment()]),
      mk('block_comment_word', 'x = 1', [[0, 0, 0, 5]], [blockComment()]),
      mk('block_comment_uncomment', '""" x = 1 """', [[0, 0, 0, 13]], [blockComment()]),
      mk('notin_squote_in_string', 's = "it"', [sc(0, 7)], [ty("'")], [kind(0, 4, 8, 'string')]),
      mk('notin_squote_in_comment', '# don', [sc(0, 5)], [ty("'")], [kind(0, 0, 5, 'comment')]),
      mk('notin_dquote_in_string', 's = "hi"', [sc(0, 7)], [ty('"')], [kind(0, 4, 8, 'string')]),
      mk('notin_fstring_in_string', 's = "f"', [sc(0, 6)], [ty('"')], [kind(0, 4, 7, 'string')]),
    ],

    typescript: [
      // autoCloseBefore: ";:.,=}])>` \n\t"
      ...pairContexts('ac_paren', '(', ')', [
        ['eol', '', ''],
        ['before_ws', '', ' x'],
        ['before_word', '', 'foo'],
        ['before_semi', '', ';'],
        ['before_comma', '', ','],
        ['before_dot', '', '.'],
        ['before_colon', '', ':'],
        ['before_eq', '', '='],
        ['before_angle', '', '>'],
        ['before_backtick', '', '`'],
        ['before_plus', '', '+'],
      ]),
      ...pairContexts('ac_backtick', '`', '`', [
        ['eol', '', ''],
        ['before_ws', '', ' x'],
        ['before_word', '', 'foo'],
        ['before_semi', '', ';'],
      ]),
      mk('ac_template_interp', '`hello $`', [sc(0, 8)], [ty('{')]),
      mk('ac_jsdoc_open', '', [sc(0, 0)], [ty('/'), ty('*'), ty('*')]),
      mk('overtype_backtick', '', [sc(0, 0)], [ty('`'), ty('`')]),
      mk('del_auto_backtick', '', [sc(0, 0)], [ty('`'), bs()]),
      mk('surround_backtick', 'hello', [[0, 0, 0, 5]], [ty('`')]),
      mk('surround_squote', 'hello', [[0, 0, 0, 5]], [ty("'")]),
      mk('surround_dollar', 'name', [[0, 0, 0, 4]], [ty('$')]),

      // onEnterRules: JSDoc, switch/case, single-line if, brackets, line comments
      mk('enter_jsdoc_between', '/** */', [sc(0, 3)], [enter()]),
      mk('enter_jsdoc_between_indented', '    /** */', [sc(0, 7)], [enter()]),
      mk('enter_jsdoc_open_text', '/** hello', [sc(0, 9)], [enter()]),
      mk('enter_jsdoc_cont', '/**\n * line 1', [sc(1, 9)], [enter()]),
      mk('enter_jsdoc_end', '/**\n * line 1\n */', [sc(2, 3)], [enter()]),
      mk('enter_jsdoc_end_dashes', '/**\n *-----*/', [sc(1, 9)], [enter()]),
      mk('enter_switch_case', '    case 1:', [sc(0, 11)], [enter()]),
      mk('enter_switch_default', '    default:', [sc(0, 12)], [enter()]),
      mk('enter_between_braces', 'function f() {}', [sc(0, 14)], [enter()]),
      mk('enter_between_parens', 'foo()', [sc(0, 4)], [enter()]),
      mk('enter_between_brackets', 'const a = [];', [sc(0, 11)], [enter()]),
      mk('enter_between_braces_with_trailing', 'if (x) {a}', [sc(0, 8)], [enter()]),
      mk('enter_after_arrow_indent_next', 'const f = () =>', [sc(0, 15)], [enter()]),
      mk('enter_after_if_no_brace', 'if (cond)', [sc(0, 9)], [enter()]),
      mk('enter_single_line_if_outdent', 'if (cond)\n    doWork();', [sc(1, 13)], [enter()]),
      mk('enter_inside_line_comment', '// part1 part2', [sc(0, 8)], [enter()]),
      mk('type_close_brace_dedents', 'function f() {\n    ', [sc(1, 4)], [ty('}')]),

      // notIn contexts
      mk('notin_squote_in_string', 'const s = "it";', [sc(0, 13)], [ty("'")], [kind(0, 10, 14, 'string')]),
      mk('notin_squote_in_comment', '// don', [sc(0, 6)], [ty("'")], [kind(0, 0, 6, 'comment')]),
      mk('notin_backtick_in_string', 'const s = "hi";', [sc(0, 13)], [ty('`')], [kind(0, 10, 14, 'string')]),
      mk('notin_backtick_in_comment', '// code ', [sc(0, 8)], [ty('`')], [kind(0, 0, 8, 'comment')]),
      mk('notin_dquote_in_string', 'const s = "hi";', [sc(0, 13)], [ty('"')], [kind(0, 10, 14, 'string')]),
      mk('notin_dquote_in_comment', '// say ', [sc(0, 7)], [ty('"')], [kind(0, 0, 7, 'comment')]),

      // Comments
      mk('line_comment_multi', 'const a = 1;\nconst b = 2;', [[0, 0, 1, 5]], [lineComment()]),
      mk('block_comment_inline', 'const a = 1;', [[0, 6, 0, 7]], [blockComment()]),
    ],

    json: [
      ...pairContexts('ac_brace', '{', '}', [['eol', '', ''], ['before_ws', '', ' '], ['before_word', '', 'abc']]),
      ...pairContexts('ac_bracket', '[', ']', [['eol', '', ''], ['before_comma', '', ',']]),
      ...pairContexts('ac_dquote', '"', '"', [['eol', '', ''], ['before_colon', '', ':'], ['before_word', '', 'key']]),
      mk('overtype_auto_dquote', '', [sc(0, 0)], [ty('"'), ty('k'), ty('"')]),
      mk('overtype_user_dquote', '""', [sc(0, 1)], [ty('"')]),
      mk('del_auto_brace', '', [sc(0, 0)], [ty('{'), bs()]),
      mk('del_auto_dquote', '', [sc(0, 0)], [ty('"'), bs()]),
      mk('surround_dquote', 'key', [[0, 0, 0, 3]], [ty('"')]),
      mk('surround_brace', '"a": 1', [[0, 0, 0, 6]], [ty('{')]),
      mk('enter_between_braces', '{}', [sc(0, 1)], [enter()]),
      mk('enter_between_brackets', '{"a": []}', [sc(0, 7)], [enter()]),
      mk('enter_after_open_brace', '{', [sc(0, 1)], [enter()]),
      mk('enter_after_open_bracket', '{\n    "a": [', [sc(1, 10)], [enter()]),
      mk('type_close_brace_dedents', '{\n    ', [sc(1, 4)], [ty('}')]),
      mk('type_close_bracket_dedents', '[\n    ', [sc(1, 4)], [ty(']')]),
      mk('notin_brace_in_string', '{"a": "hi"}', [sc(0, 9)], [ty('{')], [kind(0, 6, 10, 'string')]),
      mk('notin_bracket_in_string', '{"a": "hi"}', [sc(0, 9)], [ty('[')], [kind(0, 6, 10, 'string')]),
      mk('notin_dquote_in_string', '{"a": "hi"}', [sc(0, 9)], [ty('"')], [kind(0, 6, 10, 'string')]),
      mk('notin_dquote_in_comment', '// note ', [sc(0, 8)], [ty('"')], [kind(0, 0, 8, 'comment')]),
      mk('line_comment_single', '    "a": 1', [sc(0, 4)], [lineComment()]),
      mk('block_comment_inline', '{"a": 1}', [[0, 1, 0, 7]], [blockComment()]),
    ],
  };

  mkdirSync(outDir, { recursive: true });
  let total = 0;
  for (const [langId, relPath] of Object.entries(LANG_CONFIG_PATHS)) {
    const raw = parseJsonc(readFileSync(resolve(extRoot, relPath), 'utf8'));
    const config = toLanguageConfiguration(raw);
    const recorded = CASES[langId].map(spec => runLangCase(langId, config, spec));
    total += recorded.length;
    writeFileSync(resolve(outDir, langId + '.json'), JSON.stringify({ language: langId, config: relPath, cases: recorded }, null, 2) + '\n');
    console.log(langId, recorded.length, 'cases');
  }
  console.log('total', total, 'cases');
}
