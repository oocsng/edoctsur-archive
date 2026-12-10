// Usage: node tools/golden/terminal.mjs <code-oss dir> <out.json>
// Records how xterm.js (the emulator VS Code uses, @xterm/headless with the Unicode 11 widths VS Code turns on)
// leaves the buffer after each input. edoctsur-terminal's Screen must produce the same snapshot.
import { mkdirSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';

const [root, out] = process.argv.slice(2);
if (!root || !out) {
  console.error('usage: terminal.mjs <code-oss dir> <out.json>');
  process.exit(2);
}
const require = createRequire(resolve(root, 'package.json'));
const { Terminal } = require('@xterm/headless');
const { Unicode11Addon } = require('@xterm/addon-unicode11');

const E = '\x1b[';
const lines = (n, prefix = 'L') => Array.from({ length: n }, (_, i) => prefix + String(i + 1).padStart(2, '0')).join('\r\n');
const fill = (rows, cols) => Array.from({ length: rows }, (_, r) => String.fromCharCode(97 + r).repeat(cols)).join('');

// [name, input, cols, rows, scrollback]
const cases = [
  ['textBasic', 'hello\r\nworld'],
  ['wrapLastCol', 'abcdefghijKL', 10, 3],
  ['pendingWrap', 'abcdefghij', 10, 3],
  ['crLfBsHt', 'ab\bc\tX\r\nY\rZ'],
  ['tabsToEnd', '\t\t\t\tE'],
  ['tabSetAndClear', '   \x1bH\r\tX' + E + '3g\r\n\tY'],
  ['sgrFlags', E + '1mB' + E + '22m' + E + '2mD' + E + '22m' + E + '3mI' + E + '23m' + E + '4mU' + E + '24m' + E + '5mK' + E + '25m' + E + '7mV' + E + '27m' + E + '8mH' + E + '28m' + E + '9mS' + E + '29m' + E + '53mO' + E + '55mn'],
  ['sgr16', [30, 31, 32, 33, 34, 35, 36, 37].map((c) => E + c + 'mf').join('') + [40, 41, 42, 43, 44, 45, 46, 47].map((c) => E + c + 'mb').join('') + E + '0m'],
  ['sgrBright', [90, 91, 92, 93, 94, 95, 96, 97].map((c) => E + c + 'mf').join('') + [100, 101, 102, 103, 104, 105, 106, 107].map((c) => E + c + 'mb').join('') + E + '0m'],
  ['sgr256', E + '38;5;196mx' + E + '48;5;21my' + E + '38;5;244mz' + E + '0m'],
  ['sgrTruecolor', E + '38;2;1;2;3ma' + E + '48;2;250;128;0mb' + E + '0m'],
  ['sgrColon', E + '38:2::10:20:30ma' + E + '48:5:100mb' + E + '0m'],
  ['sgrReset', E + '1;31;42ma' + E + '0mb' + E + '1;31mc' + E + '39md' + E + '49me' + E + '0m'],
  ['boldThenColor', E + '1;34mbold blue' + E + '0m'],
  ['cup', E + '3;5HX' + E + 'HY' + E + '10;30HZ'],
  ['cursorRelative', E + '3;3H' + E + 'AU' + E + '2BD' + E + '3CF' + E + '2DB'],
  ['chaVpa', E + '5GX' + E + '4dY'],
  ['cnlCpl', E + '3;5H' + E + '2Ea' + E + '1Fb'],
  ['saveRestore', E + '2;2H\x1b7' + E + '5;5HX\x1b8Y'],
  ['cursorHidden', 'a' + E + '?25l'],
  ['cursorShownAgain', 'a' + E + '?25l' + E + '?25h'],
  ['ed0', fill(6, 20) + E + '3;5H' + E + '0J'],
  ['ed1', fill(6, 20) + E + '3;5H' + E + '1J'],
  ['ed2', fill(6, 20) + E + '3;5H' + E + '2J'],
  ['ed3', lines(12) + E + '3J', 20, 6, 10],
  ['el0', 'abcdefghij' + E + '1;5H' + E + '0K'],
  ['el1', 'abcdefghij' + E + '1;5H' + E + '1K'],
  ['el2', 'abcdefghij' + E + '1;5H' + E + '2K'],
  ['eraseWithBackground', 'abcdefghij' + E + '44m' + E + '1;5H' + E + '0K' + E + '0m'],
  ['ech', 'abcdefghij' + E + '1;3H' + E + '3X'],
  ['ich', 'abcdefghij' + E + '1;3H' + E + '2@XY'],
  ['dch', 'abcdefghij' + E + '1;3H' + E + '2P'],
  ['insertMode', 'abcdef' + E + '1;3H' + E + '4hXY' + E + '4l'],
  ['il', lines(6) + E + '2;1H' + E + '2L'],
  ['dl', lines(6) + E + '2;1H' + E + '2M'],
  ['su', lines(6) + E + '2S'],
  ['sd', lines(6) + E + '1T'],
  ['regionLf', lines(6) + E + '2;4r' + E + '4;1H\n\nX'],
  ['regionRi', lines(6) + E + '2;4r' + E + '2;1H\x1bMX'],
  ['regionInd', lines(6) + E + '2;4r' + E + '4;1H\x1bDX'],
  ['lfBelowRegion', lines(6) + E + '2;4r' + E + '6;1H\n\nZ'],
  ['altScreenLeft', 'main' + E + '?1049halt' + E + '?1049l'],
  ['altScreenActive', 'main\r\n' + E + '?1049halt'],
  ['appCursor', E + '?1h'],
  ['bracketedPaste', E + '?2004h'],
  ['noAutowrap', E + '?7labcdefghijKLMN', 10, 3],
  ['wideCjk', '中文字'],
  ['wideAtLastCol', 'abcd中', 5, 3],
  ['emoji', '\u{1F600}a'],
  ['combining', 'éx'],
  ['vietnamese', 'Tiếng Việt'],
  ['oscTitleBel', '\x1b]0;hello\x07x'],
  ['oscTitleSt', '\x1b]2;world\x1b\\x'],
  ['dsr', E + '3;4H' + E + '6n'],
  ['da', E + 'c'],
  ['scrollbackCap', lines(30), 10, 5, 10],
  ['ris', 'abc' + E + '31m\x1bcx'],
];

function color(cell, fg) {
  const isDefault = fg ? cell.isFgDefault() : cell.isBgDefault();
  if (isDefault) return 'd';
  const v = fg ? cell.getFgColor() : cell.getBgColor();
  if (fg ? cell.isFgRGB() : cell.isBgRGB()) return '#' + v.toString(16).padStart(6, '0');
  return 'i' + v;
}

function flags(c) {
  return (c.isBold() ? 'b' : '') + (c.isDim() ? 'd' : '') + (c.isItalic() ? 'i' : '') + (c.isUnderline() ? 'u' : '') +
    (c.isBlink() ? 'k' : '') + (c.isInverse() ? 'v' : '') + (c.isInvisible() ? 'h' : '') + (c.isStrikethrough() ? 's' : '') +
    (c.isOverline() ? 'o' : '');
}

async function run([name, input, cols = 20, rows = 6, scrollback = 100]) {
  const term = new Terminal({ cols, rows, scrollback, allowProposedApi: true });
  term.loadAddon(new Unicode11Addon());
  term.unicode.activeVersion = '11';
  let responses = '';
  let title = '';
  term.onData((d) => { responses += d; });
  term.onTitleChange((t) => { title = t; });
  await new Promise((r) => term.write(input, r));
  const buf = term.buffer.active;
  const outLines = [];
  for (let y = 0; y < buf.length; y++) {
    const line = buf.getLine(y);
    const cells = [];
    for (let x = 0; x < cols; x++) {
      const c = line.getCell(x);
      const width = c.getWidth();
      const text = c.getChars() === '' && width === 1 ? ' ' : c.getChars();
      cells.push([text, width, color(c, true), color(c, false), flags(c)]);
    }
    while (cells.length) {
      const [t, w, fg, bg, f] = cells[cells.length - 1];
      if (t === ' ' && w === 1 && fg === 'd' && bg === 'd' && f === '') cells.pop();
      else break;
    }
    outLines.push({ wrapped: line.isWrapped, cells });
  }
  const result = {
    name, cols, rows, scrollback, input,
    lines: outLines,
    cursor: [buf.cursorX, buf.cursorY],
    cursorVisible: !term._core.coreService.isCursorHidden,
    title,
    modes: {
      appCursor: term.modes.applicationCursorKeysMode,
      bracketedPaste: term.modes.bracketedPasteMode,
      altScreen: buf.type === 'alternate',
    },
    responses,
  };
  term.dispose();
  return result;
}

const results = [];
for (const c of cases) results.push(await run(c));
mkdirSync(dirname(out), { recursive: true });
writeFileSync(out, JSON.stringify(results, null, 1) + '\n');
console.log('wrote ' + results.length + ' cases to ' + out);
