// Usage: node tools/assets/copy-builtin-extensions.mjs <code-oss dir> <out dir>
// Copies Code-OSS built-in declarative extensions (languages, grammars, themes, iconThemes),
// converts theme-seti's seti.woff to seti.ttf, and rewrites its icon theme JSON to use the .ttf.
import {
  copyFileSync,
  cpSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from 'node:fs';
import { join, resolve } from 'node:path';
import { woffToTtf } from './woff-to-ttf.mjs';

const CONTRIBUTE_KEYS = ['languages', 'grammars', 'themes', 'iconThemes'];
const SKIP_EXTENSIONS = new Set(['vscode-colorize-tests', 'copilot']);
const DECLARATIVE_DIRS = new Set(['syntaxes', 'themes', 'icons', 'snippets', 'fileicons', 'languages']);

const [codeOssDir, outDir] = process.argv.slice(2);
if (!codeOssDir || !outDir) {
  console.error('usage: copy-builtin-extensions.mjs <code-oss dir> <out dir>');
  process.exit(2);
}

const srcRoot = join(resolve(codeOssDir), 'extensions');
const dstRoot = resolve(outDir);
rmSync(dstRoot, { recursive: true, force: true });
mkdirSync(dstRoot, { recursive: true });

function isDeclarativeFile(name) {
  return (
    name === 'package.json' ||
    name === 'package.nls.json' ||
    (name.includes('language-configuration') && name.endsWith('.json'))
  );
}

function measureTree(dir) {
  let files = 0;
  let bytes = 0;
  for (const ent of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, ent.name);
    if (ent.isDirectory()) {
      const sub = measureTree(p);
      files += sub.files;
      bytes += sub.bytes;
    } else {
      files += 1;
      bytes += statSync(p).size;
    }
  }
  return { files, bytes };
}

const copied = [];
const skipped = [];

for (const ent of readdirSync(srcRoot, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
  if (!ent.isDirectory()) continue;
  const name = ent.name;
  const extSrc = join(srcRoot, name);
  const pkgPath = join(extSrc, 'package.json');

  if (SKIP_EXTENSIONS.has(name)) {
    skipped.push(`${name} (excluded)`);
    continue;
  }
  if (!existsSync(pkgPath)) {
    skipped.push(`${name} (no package.json)`);
    continue;
  }

  const pkg = JSON.parse(readFileSync(pkgPath, 'utf8'));
  const contributes = pkg.contributes ?? {};
  const matched = CONTRIBUTE_KEYS.filter((k) => Array.isArray(contributes[k]) && contributes[k].length > 0);
  if (matched.length === 0) {
    skipped.push(`${name} (no target contributions)`);
    continue;
  }

  const extDst = join(dstRoot, name);
  mkdirSync(extDst, { recursive: true });

  for (const child of readdirSync(extSrc, { withFileTypes: true })) {
    const from = join(extSrc, child.name);
    const to = join(extDst, child.name);
    if (child.isDirectory() && DECLARATIVE_DIRS.has(child.name)) {
      cpSync(from, to, { recursive: true, filter: (src) => !/\.(js|html)$/i.test(src) }); // build scripts and previews aren't data
    } else if (child.isFile() && isDeclarativeFile(child.name)) {
      copyFileSync(from, to);
    }
  }

  // Convert theme-seti's WOFF 1 font to TTF and point the icon theme JSON at it.
  if (name === 'theme-seti') {
    const iconsDir = join(extDst, 'icons');
    const woffPath = join(iconsDir, 'seti.woff');
    const ttfPath = join(iconsDir, 'seti.ttf');
    writeFileSync(ttfPath, woffToTtf(readFileSync(woffPath)));
    rmSync(woffPath);

    const themeJsonPath = join(iconsDir, 'vs-seti-icon-theme.json');
    const themeJson = JSON.parse(readFileSync(themeJsonPath, 'utf8'));
    let rewrote = false;
    for (const font of themeJson.fonts ?? []) {
      for (const src of font.src ?? []) {
        if (src.path === './seti.woff') {
          src.path = './seti.ttf';
          src.format = 'truetype';
          rewrote = true;
        }
      }
    }
    if (!rewrote) throw new Error('expected ./seti.woff entry in vs-seti-icon-theme.json');
    writeFileSync(themeJsonPath, JSON.stringify(themeJson, null, '\t') + '\n');
  }

  // Verify every contributed declarative path exists in the output.
  const verify = (rel) => {
    if (!rel) return;
    const target = join(extDst, rel);
    if (!existsSync(target)) {
      throw new Error(`${name}: contributed path missing after copy: ${rel}`);
    }
  };
  for (const l of contributes.languages ?? []) verify(l.configuration);
  for (const g of contributes.grammars ?? []) verify(g.path);
  for (const t of contributes.themes ?? []) verify(t.path);
  for (const it of contributes.iconThemes ?? []) verify(it.path);
  for (const s of contributes.snippets ?? []) verify(s.path);

  copied.push(name);
}

const { files, bytes } = measureTree(dstRoot);
console.log(`copied ${copied.length} extensions (${files} files, ${(bytes / 1048576).toFixed(2)} MB) -> ${outDir}`);
console.log(`skipped ${skipped.length} extensions`);
