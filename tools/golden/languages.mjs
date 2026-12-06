// Usage: node tools/golden/languages.mjs <code-oss dir> <out file>
// Registers all bundled extensions' language contributions in Code-OSS's LanguagesRegistry
// and records guessLanguageIdByFilepathOrFirstLine + display names as golden JSON.
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const [root, out] = process.argv.slice(2);
if (!root || !out) {
  console.error('usage: languages.mjs <code-oss dir> <out file>');
  process.exit(2);
}

const oss = p => import(pathToFileURL(resolve(root, 'out/vs', p)).href);
const { LanguagesRegistry } = await oss('editor/common/services/languagesRegistry.js');
const { URI } = await oss('base/common/uri.js');

function readJson(path) {
  const raw = readFileSync(path, 'utf8');
  return JSON.parse(raw.startsWith('\ufeff') ? raw.slice(1) : raw);
}

function loadNls(extDir) {
  const nlsPath = join(extDir, 'package.nls.json');
  if (!existsSync(nlsPath)) return null;
  const obj = readJson(nlsPath);
  const table = new Map();
  for (const [k, v] of Object.entries(obj)) {
    if (typeof v === 'string') table.set(k, v);
    else if (v && typeof v === 'object' && typeof v.message === 'string') table.set(k, v.message);
  }
  return table;
}

function applyNls(value, table) {
  if (!table) return value;
  if (typeof value === 'string') {
    if (value.length > 2 && value.startsWith('%') && value.endsWith('%')) {
      const key = value.slice(1, -1);
      if (table.has(key)) return table.get(key);
    }
    return value;
  }
  if (Array.isArray(value)) return value.map(v => applyNls(v, table));
  if (value && typeof value === 'object') {
    const outObj = {};
    for (const [k, v] of Object.entries(value)) outObj[k] = applyNls(v, table);
    return outObj;
  }
  return value;
}

const reg = new LanguagesRegistry();
const extRoot = resolve(dirname(fileURLToPath(import.meta.url)), '../../assets/extensions');
for (const dir of readdirSync(extRoot).sort()) {
  const extDir = join(extRoot, dir);
  const pkgPath = join(extDir, 'package.json');
  if (!existsSync(pkgPath)) continue;
  const manifest = applyNls(readJson(pkgPath), loadNls(extDir));
  for (const lang of manifest.contributes?.languages || []) {
    reg.registerLanguage(lang);
  }
}

const INPUTS = [
  // Plan-required cases
  ['main.rs', ''],
  ['a.h', ''],
  ['a.hpp', ''],
  ['CMakeLists.txt', ''],
  ['Makefile', ''],
  ['Dockerfile', ''],
  ['.gitignore', ''],
  ['a.d.ts', ''],
  ['a.test.ts', ''],
  ['x.JSON', ''],
  ['settings.json', ''],
  ['package.json', ''],
  ['tsconfig.json', ''],
  ['script', '#!/usr/bin/env python3'],
  ['README', ''],
  ['a.unknownext', ''],

  // Case-insensitivity & exact filenames
  ['MAKEFILE', ''],
  ['GNUmakefile', ''],
  ['launch.json', ''],
  ['tasks.json', ''],
  ['keybindings.json', ''],
  ['devcontainer.json', ''],
  ['bun.lock', ''],
  ['composer.lock', ''],
  ['.watchmanconfig', ''],
  ['.vscodeignore', ''],
  ['.npmignore', ''],
  ['gitconfig', ''],
  ['.editorconfig', ''],
  ['.npmrc', ''],
  ['COMMIT_EDITMSG', ''],
  ['git-rebase-todo', ''],
  ['.env', ''],
  ['.bashrc', ''],
  ['.zprofile', ''],

  // Compound & non-dot extensions
  ['a.hpp.in', ''],
  ['a.h.in', ''],
  ['bundle.js.map', ''],
  ['style.css.map', ''],
  ['app.ts.map', ''],
  ['.eslintrc', ''],
  ['.eslintrc.json', ''],
  ['app.eslintrc.json', ''],
  ['my.toolset.jsonc', ''],
  ['dark-color-theme.json', ''],
  ['my-icon-theme.json', ''],
  ['language-configuration.json', ''],
  ['review.prompt.md', ''],
  ['coding.instructions.md', ''],
  ['copilot-instructions.md', ''],
  ['helper.agent.md', ''],
  ['mode.chatmode.md', ''],
  ['app.csproj.user', ''],
  ['app.vcxproj.filters', ''],
  ['app.log', ''],
  ['my.log.1', ''],
  ['.json', ''],
  ['.rs', ''],

  // All bundled filenamePatterns + precedence & boundary checks
  ['.claude/agents/helper.md', ''],
  ['.claude/agents/copilot-instructions.md', ''],
  ['.claude/rules/style.md', ''],
  ['.claude/rules/nested/deep/style.md', ''],
  ['.claude/rules-extra/style.md', ''],
  ['.config/git/config', ''],
  ['.cursor/rule.mdc', ''],
  ['.cursor/sub/rule.mdc', ''],
  ['.git/config', ''],
  ['not.git/config', ''],
  ['.github/agents/bot.md', ''],
  ['.github/hooks/pre.json', ''],
  ['.github/hooks/snippets.json', ''],
  ['User/profiles/default/snippets/rust.json', ''],
  ['User/profiles/a/b/snippets/rust.json', ''],
  ['User/snippets/rust.json', ''],
  ['User/snippets/settings.json', ''],
  ['User/snippets/tsconfig.app.json', ''],
  ['rebase-merge/done', ''],
  ['snippets.json', ''],
  ['sub/snippets-extra.json', ''],
  ['mysnippets.json', ''],
  ['docker-compose.yml', ''],
  ['DOCKER-COMPOSE.YAML', ''],
  ['compose.yaml', ''],
  ['compose.yml', ''],
  ['compose.prod.yaml', ''],
  ['compose.dev.yml', ''],
  ['.env.local', ''],
  ['Containerfile.dev', ''],
  ['Dockerfile.prod', ''],
  ['dockerfile.PROD', ''],
  ['Jenkinsfile', ''],
  ['Jenkinsfile.ci', ''],
  ['jsconfig-base.json', ''],
  ['jsconfig.app.json', ''],
  ['tsconfig-base.json', ''],
  ['tsconfig.app.json', ''],
  ['TSCONFIG.APP.JSON', ''],

  // First-line detection (all bundled firstLine languages + precedence & edge cases)
  ['script', '#!/usr/bin/env groovy'],
  ['script', '#!/usr/bin/env node'],
  ['script', '#!/usr/bin/env julia'],
  ['script', '#!/usr/bin/make -f'],
  ['script', '#!/usr/bin/env perl'],
  ['script', '#!/usr/bin/env perl6'],
  ['script', 'use v6;'],
  ['script', 'hello raku'],
  ['script', '#!/usr/bin/env php'],
  ['script', '#!/usr/bin/env pwsh'],
  ['script', '#!/usr/bin/python'],
  ['script', '#!/usr/bin/env ruby'],
  ['script', '#!/bin/bash'],
  ['script', '#!/bin/sh'],
  ['script', '# -*- mode: shell-script -*-'],
  ['script', '#!/usr/bin/env deno'],
  ['script', '#!/usr/bin/env bun'],
  ['script', '<?xml version="1.0"?>'],
  ['script', '<svg xmlns="http://www.w3.org/2000/svg">'],
  ['script', '<!doctype svg>'],
  ['script', '#cloud-config'],
  ['script', '#!/usr/bin/env PYTHON3'],
  ['script', '  #!/usr/bin/env python3'],
  ['script', '<?XML version="1.0"?>'],
  ['script', '#!/usr/bin/env python3 # raku'],
  ['a.txt', '#!/usr/bin/env python3'],
  ['a.rs', '#!/usr/bin/env python3'],
  ['a.unknownext', '#!/usr/bin/env python3'],

  // Broad language coverage
  ['main.c', ''],
  ['main.cpp', ''],
  ['main.cu', ''],
  ['main.m', ''],
  ['main.mm', ''],
  ['main.cs', ''],
  ['main.fs', ''],
  ['main.go', ''],
  ['main.java', ''],
  ['main.js', ''],
  ['main.jsx', ''],
  ['main.mjs', ''],
  ['main.cjs', ''],
  ['main.ts', ''],
  ['main.tsx', ''],
  ['main.mts', ''],
  ['main.cts', ''],
  ['main.py', ''],
  ['main.rb', ''],
  ['main.php', ''],
  ['main.pl', ''],
  ['main.raku', ''],
  ['main.ps1', ''],
  ['main.bat', ''],
  ['main.sh', ''],
  ['main.swift', ''],
  ['main.lua', ''],
  ['main.dart', ''],
  ['main.r', ''],
  ['main.jl', ''],
  ['main.groovy', ''],
  ['main.clj', ''],
  ['main.coffee', ''],
  ['main.html', ''],
  ['main.css', ''],
  ['main.scss', ''],
  ['main.less', ''],
  ['main.xml', ''],
  ['main.svg', ''],
  ['main.yaml', ''],
  ['main.yml', ''],
  ['main.ini', ''],
  ['main.sql', ''],
  ['main.md', ''],
  ['main.tex', ''],
  ['main.bib', ''],
  ['main.diff', ''],
  ['main.hlsl', ''],
  ['main.vb', ''],
  ['main.pug', ''],
  ['main.handlebars', ''],
  ['main.cshtml', ''],
  ['notes.txt', ''],
];

const cases = INPUTS.map(([file, firstLine]) => {
  const raw = reg.guessLanguageIdByFilepathOrFirstLine(URI.file('/work/' + file), firstLine);
  const id = !raw.length || raw[0] === 'unknown' ? 'plaintext' : raw[0];
  return { file, firstLine, id };
});

const displayNames = {};
for (const id of reg.getRegisteredLanguageIds().sort()) {
  const name = reg.getLanguageName(id);
  if (name !== null) displayNames[id] = name;
}
for (const c of cases) {
  if (!(c.id in displayNames)) displayNames[c.id] = reg.getLanguageName(c.id) ?? c.id;
}

mkdirSync(dirname(resolve(out)), { recursive: true });
writeFileSync(out, JSON.stringify({ cases, displayNames }, null, 2) + '\n');
console.log(cases.length, 'cases,', Object.keys(displayNames).length, 'displayNames');
