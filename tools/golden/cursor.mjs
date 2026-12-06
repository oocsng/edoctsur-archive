// Usage: node --import ./tools/golden/css-hook.mjs tools/golden/cursor.mjs <code-oss dir> <out dir>
// Drives Code-OSS's real editor model and cursor commands (compiled output) on fixed texts and records
// before/after selections (0-based line, UTF-16 column) and text. The Rust editor must reproduce them.
import { mkdirSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const [root, outDir] = process.argv.slice(2);
if (!root || !outDir) { console.error('usage: cursor.mjs <code-oss dir> <out dir>'); process.exit(2); }
await import(new URL('./dom-stub.mjs', import.meta.url).href);
const oss = p => import(pathToFileURL(resolve(root, 'out/vs', p)).href);
const { CoreEditingCommands, CoreNavigationCommands } = await oss('editor/browser/coreCommands.js');
const W = await oss('editor/contrib/wordOperations/browser/wordOperations.js');
const M = await oss('editor/contrib/multicursor/browser/multicursor.js');
const { withTestCodeEditor } = await oss('editor/test/browser/testCodeEditor.js');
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
