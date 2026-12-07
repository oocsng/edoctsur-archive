// Usage: node tools/golden/json-edit.mjs <code-oss dir> <out dir>
// Records Code-OSS's jsonEdit.setProperty + applyEdits (the settings and keybindings editors' writes)
// on settings objects and keybinding arrays. value null with remove:true means "remove".
import { mkdirSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const [root, outDir] = process.argv.slice(2);
if (!root || !outDir) {
  console.error('usage: json-edit.mjs <code-oss dir> <out dir>');
  process.exit(2);
}
const { setProperty, applyEdits } = await import(pathToFileURL(resolve(root, 'out/vs/base/common/jsonEdit.js')).href);

const KB0 = '// Place your key bindings in this file to override the defaults\n[\n]';
const kb1 = '[\n    {\n        "key": "ctrl+b",\n        "command": "workbench.action.togglePanel"\n    }\n]';
const kb2 = '[\n    {\n        "key": "ctrl+b",\n        "command": "a"\n    },\n    {\n        "key": "ctrl+j",\n        "command": "b"\n    }\n]';
const kbWhen = '[\n    {\n        "key": "ctrl+b",\n        "command": "a",\n        "when": "editorTextFocus"\n    }\n]';
const two = '{\n    "editor.fontSize": 16,\n    "editor.find.loop": false\n}';
const R = undefined; // remove
const cases = [
  ['setEmpty', '{\n}', ['editor.fontSize'], 16],
  ['setEmptyFile', '', ['editor.fontSize'], 16],
  ['setBraces', '{}', ['editor.fontSize'], 16],
  ['setSecond', '{\n    "editor.fontSize": 16\n}', ['editor.find.loop'], false],
  ['replace', '{\n    // my font\n    "editor.fontSize": 16, // keep\n    "editor.find.loop": false\n}', ['editor.fontSize'], 18],
  ['replaceBool', two, ['editor.find.loop'], true],
  ['remove', two, ['editor.fontSize'], R],
  ['removeLast', '{\n    "editor.fontSize": 16\n}', ['editor.fontSize'], R],
  ['removeMiddle', '{\n    "a": 1,\n    "b": 2,\n    "c": 3\n}', ['b'], R],
  ['removeMissing', two, ['nope'], R],
  ['setObj', '{\n}', ['search.exclude'], { '**/target': true }],
  ['setObjSecond', '{\n    "editor.fontSize": 16\n}', ['files.exclude'], { '**/.git': true, '**/.svn': true }],
  ['setString', '{\n}', ['editor.fontFamily'], 'Consolas, "Courier New", a\\b'],
  ['setNull', '{\n}', ['workbench.iconTheme'], null],
  ['trailingComma', '{\n    "a": 1,\n}', ['b'], 2],
  ['commentOnly', '{\n    // note\n}', ['a'], 1],
  ['commentAfterLast', '{\n    "a": 1 // one\n}', ['b'], 2],
  ['tabs', '{\n\t"a": 1\n}', ['b'], 2, { tabSize: 4, insertSpaces: false }],
  ['tabsObj', '{\n\t"a": 1\n}', ['b'], { c: true }, { tabSize: 4, insertSpaces: false }],
  ['crlf', '{\r\n    "a": 1\r\n}', ['b'], 2, { eol: '\r\n' }],
  ['twoSpaces', '{\n  "a": 1\n}', ['b'], { c: 1 }, { tabSize: 2 }],
  ['kbAppendEmpty', KB0, [-1], { key: 'ctrl+b', command: 'workbench.action.togglePanel' }],
  ['kbAppendEmptyFile', '', [-1], { key: 'ctrl+b', command: 'workbench.action.togglePanel' }],
  ['kbAppendSecond', kb1, [-1], { key: 'ctrl+j', command: '-workbench.action.togglePanel' }],
  ['kbAppendWhen', kb1, [-1], { key: 'ctrl+k ctrl+x', command: 'b', when: 'editorTextFocus && !inputFocus' }],
  ['kbSetKey', kb1, [0, 'key'], 'ctrl+k'],
  ['kbSetSecondKey', kb2, [1, 'key'], 'ctrl+shift+j'],
  ['kbSetWhenAdd', kb1, [0, 'when'], 'editorTextFocus'],
  ['kbSetWhenReplace', kbWhen, [0, 'when'], 'panelFocus'],
  ['kbRemoveWhen', kbWhen, [0, 'when'], R],
  ['kbRemoveFirst', kb2, [0], R],
  ['kbRemoveLast', kb2, [1], R],
  ['kbRemoveOnly', kb1, [0], R],
  ['kbAppendAfterComment', '[\n    {\n        "key": "ctrl+b",\n        "command": "a"\n    }\n    // trailing note\n]', [-1], { key: 'ctrl+j', command: 'b' }],
  ['kbAppendCommentedFile', KB0.replace('[\n]', '[\n    // {\n    //     "key": "x"\n    // }\n]'), [-1], { key: 'ctrl+b', command: 'a' }],
  ['kbRemoveOnlyWithComment', '[\n    // c\n    {\n        "key": "x"\n    }\n]', [0], R],
  ['removeAfterComment', '{\n    // c\n    "a": 1\n}', ['a'], R],
  ['setNestedCompact', '{"a":{"b":1}}', ['a', 'c'], 2],
  ['removeSameLine', '{\n    "a": 1, "b": 2\n}', ['a'], R],
  ['replaceArrayWithNested', '{\n    "a": [1,2]\n}', ['a'], { x: [1, { y: null }] }],
  ['compactSetThird', '{"a":1,"b":2}', ['c'], 3],
  ['compactSpaced', '{ "a": 1 }', ['b'], 2],
  ['compactReplace', '{"a":1,"b":2}', ['a'], 5],
  ['compactRemove', '{"a":1,"b":2}', ['b'], R],
  ['compactArrayAppend', '[{"key":"x","command":"y"}]', [-1], { key: 'ctrl+b', command: 'a' }],
  ['looseLineReplace', '{\n    "a":1,\n    "b":   2\n}', ['a'], 3],
  ['looseLineAppend', '{\n    "a":1,\n    "b":   2\n}', ['c'], 3],
  ['compactComment', '{"a":1 /* x */,"b":2}', ['c'], 3],
  ['nestedIndentOdd', '{\n   "a": {\n      "b": 1\n   }\n}', ['a', 'c'], 2],
  ['kbInsertFirst', kb2, [0], { key: 'ctrl+x', command: 'z' }],
  ['kbInsertMiddle', kb2, [1], { key: 'ctrl+x', command: 'z' }],
  ['unicode', '{\n    // café ☕\n    "editor.fontFamily": "Ünïcode 😀",\n    "a": 1\n}', ['b'], 'ß😀'],
  ['outsideComments', '// top\n{\n    "a": 1\n} // tail', ['b'], 's'],
];

const out = cases.map(([name, text, path, value, f = {}]) => {
  const fmt = { tabSize: 4, insertSpaces: true, eol: '\n', ...f };
  let s = text;
  for (const e of setProperty(s, path, value, fmt)) s = applyEdits(s, [e]);
  return { name, text, path, value: value === undefined ? null : value, remove: value === undefined, ...fmt, expected: s };
});
mkdirSync(outDir, { recursive: true });
writeFileSync(resolve(outDir, 'json_edit.json'), JSON.stringify(out, null, 1) + '\n');
console.log(out.length, 'cases');
