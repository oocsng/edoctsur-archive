// Usage: node tools/terminal-specs/convert.mjs <code-oss dir> <out dir>
// Converts every Fig completion spec registered by Code-OSS's `terminal-suggest` extension
// (`terminalSuggestMain.ts` + `upstreamSpecs.ts`) into static JSON under `<out dir>/<name>.json`
// plus `<out dir>/index.json`. Dynamic generator functions are dropped and recorded by name
// so Rust hooks can supply local-file implementations where appropriate.

import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { registerHooks, stripTypeScriptTypes } from 'node:module';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const [codeOssDir, outDir] = process.argv.slice(2);
if (!codeOssDir || !outDir) {
  console.error('usage: convert.mjs <code-oss dir> <out dir>');
  process.exit(2);
}

const extSrc = join(resolve(codeOssDir), 'extensions', 'terminal-suggest', 'src');
const dstRoot = resolve(outDir);

// Stub modules referenced by Code-OSS completion specs.
const STUB_VSCODE = `
export const TerminalCompletionItemKind = {
  File: 0, Folder: 1, Method: 2, Alias: 3, Argument: 4, Option: 5, OptionValue: 6,
  Flag: 7, SymbolicLinkFile: 8, SymbolicLinkFolder: 9, ScmCommit: 10, ScmBranch: 11,
  ScmTag: 12, ScmStash: 13, ScmRemote: 14, PullRequest: 15, PullRequestDone: 16,
  InlineSuggestion: 17, InlineSuggestionAlwaysOnTop: 18,
};
export default { TerminalCompletionItemKind };
`;

const STUB_FILEPATHS = `
export function filepaths(options = {}) {
  return {
    __filepaths: true,
    extensions: options.extensions ?? [],
    equals: typeof options.equals === 'string' ? [options.equals] : (options.equals ?? []),
  };
}
`;

const STUB_KEYVALUE = `
export function keyValue(init = {}) {
  return { __keyValue: true, kind: 'keyValue', keys: init.keys, values: init.values, separator: init.separator ?? '=' };
}
export function keyValueList(init = {}) {
  return { __keyValue: true, kind: 'keyValueList', keys: init.keys, values: init.values, separator: init.separator ?? '=' };
}
export function valueList(init = {}) {
  return { __keyValue: true, kind: 'valueList', values: init.values };
}
`;

// Tag `const foo: Fig.Generator = {` and factory forms so generator variable names survive runtime evaluation.
function annotateGeneratorNames(tsSource) {
  let out = tsSource.replace(
    /((?:export\s+)?const\s+([A-Za-z_$][\w$]*)\s*:\s*Fig\.Generator\s*=\s*)\{/g,
    '$1{ __genName: "$2", '
  );
  out = out.replace(
    /((?:export\s+)?const\s+([A-Za-z_$][\w$]*)\s*(?::[^=;]*?Fig\.Generator)?\s*=\s*\([^)]*\)\s*(?::\s*Fig\.Generator)?\s*=>\s*\(\s*)\{/g,
    '$1{ __genName: "$2", '
  );
  out = out.replace(
    /(export\s+function\s+([A-Za-z_$][\w$]*)\s*\([^)]*\)\s*:\s*Fig\.Generator\s*\{\s*return\s*)\{/g,
    '$1{ __genName: "$2", '
  );
  return out;
}

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier === 'vscode') {
      return { url: 'stub://vscode', shortCircuit: true };
    }
    if (specifier.endsWith('/helpers/filepaths') || specifier.endsWith('/helpers/filepaths.ts')) {
      return { url: 'stub://filepaths', shortCircuit: true };
    }
    if (specifier.endsWith('/helpers/keyvalue') || specifier.endsWith('/helpers/keyvalue.ts')) {
      return { url: 'stub://keyvalue', shortCircuit: true };
    }
    if (
      (specifier.startsWith('./') || specifier.startsWith('../')) &&
      context.parentURL?.startsWith('file://') &&
      !specifier.endsWith('.ts') &&
      !specifier.endsWith('.mjs') &&
      !specifier.endsWith('.js')
    ) {
      const parentPath = fileURLToPath(context.parentURL);
      const target = resolve(dirname(parentPath), `${specifier}.ts`);
      return { url: pathToFileURL(target).href, shortCircuit: true };
    }
    return nextResolve(specifier, context);
  },
  load(url, context, nextLoad) {
    if (url === 'stub://vscode') {
      return { format: 'module', source: STUB_VSCODE, shortCircuit: true };
    }
    if (url === 'stub://filepaths') {
      return { format: 'module', source: STUB_FILEPATHS, shortCircuit: true };
    }
    if (url === 'stub://keyvalue') {
      return { format: 'module', source: STUB_KEYVALUE, shortCircuit: true };
    }
    if (url.startsWith('file://') && url.endsWith('.ts')) {
      const raw = readFileSync(fileURLToPath(url), 'utf8');
      const annotated = annotateGeneratorNames(raw);
      const js = stripTypeScriptTypes(annotated, { mode: 'transform' });
      return { format: 'module', source: js, shortCircuit: true };
    }
    return nextLoad(url, context);
  },
});

// Parse the registered spec paths from Code-OSS `terminalSuggestMain.ts` and `upstreamSpecs.ts`.
function discoverRegisteredSpecs() {
  const mainTs = readFileSync(join(extSrc, 'terminalSuggestMain.ts'), 'utf8');
  const upstreamTs = readFileSync(join(extSrc, 'upstreamSpecs.ts'), 'utf8');
  const entries = [];
  const seen = new Set();

  for (const m of mainTs.matchAll(/import\s+\w+\s+from\s+['"](\.\/completions\/[^'"]+)['"]/g)) {
    const rel = m[1];
    if (!seen.has(rel)) {
      seen.add(rel);
      const stem = rel.split('/').pop();
      entries.push({ stem, file: resolve(extSrc, `${rel}.ts`) });
    }
  }
  for (const m of upstreamTs.matchAll(/export\s+\{\s*default\s+as\s+\w+\s*\}\s+from\s+['"](\.\/completions\/upstream\/[^'"]+)['"]/g)) {
    const rel = m[1];
    if (!seen.has(rel)) {
      seen.add(rel);
      const stem = rel.split('/').pop();
      entries.push({ stem, file: resolve(extSrc, `${rel}.ts`) });
    }
  }
  return entries;
}

function asArray(v) {
  if (v === undefined || v === null) return [];
  return Array.isArray(v) ? v : [v];
}

function toStringArray(v) {
  return asArray(v)
    .filter((x) => typeof x === 'string' && x.length > 0);
}

function convertIconToKind(icon) {
  switch (icon) {
    case 'vscode://icon?type=10': return 'commit';
    case 'vscode://icon?type=11': return 'branch';
    case 'vscode://icon?type=12': return 'tag';
    case 'vscode://icon?type=13': return 'stash';
    case 'vscode://icon?type=14': return 'remote';
    case 'vscode://icon?type=15': return 'pullRequest';
    case 'vscode://icon?type=16': return 'pullRequestDone';
    default: return null;
  }
}

function convertSuggestion(s) {
  if (typeof s === 'string') {
    return { name: [s] };
  }
  if (!s || typeof s !== 'object') return null;
  const names = toStringArray(s.name);
  if (names.length === 0) return null;
  const out = { name: names };
  if (typeof s.description === 'string' && s.description.length > 0) {
    out.description = s.description;
  }
  const kind = convertIconToKind(s.icon);
  if (kind) {
    out.kind = kind;
  }
  if (s.hidden === true) {
    out.hidden = true;
  }
  return out;
}

function convertSuggestions(list) {
  const out = [];
  for (const s of asArray(list)) {
    const conv = convertSuggestion(s);
    if (conv) out.push(conv);
  }
  return out;
}

function dedupeStrings(arr) {
  return [...new Set(arr)];
}

function generatorLabel(gen) {
  if (typeof gen.__genName === 'string' && gen.__genName.length > 0) {
    return gen.__genName;
  }
  if (
    Array.isArray(gen.script) &&
    gen.script.length === 4 &&
    gen.script[0] === 'git' &&
    gen.script[1] === 'config' &&
    gen.script[2] === '--get-regexp' &&
    gen.script[3] === '.*'
  ) {
    return 'gitGenerators.configKeys';
  }
  if (Array.isArray(gen.script) && typeof gen.script[0] === 'string') {
    return `script:${gen.script[0]}`;
  }
  if (typeof gen.script === 'string' && gen.script.trim().length > 0) {
    const firstWord = gen.script.trim().split(/\s+/)[0];
    return `script:${firstWord}`;
  }
  if (typeof gen.script === 'function') {
    return 'script:fn';
  }
  if (typeof gen.custom === 'function') {
    return gen.custom.name && gen.custom.name !== 'custom' ? gen.custom.name : 'custom';
  }
  return null;
}

function convertArg(a, skippedGenerators) {
  if (!a || typeof a !== 'object') return null;
  const out = {};
  if (typeof a.name === 'string' && a.name.length > 0) out.name = a.name;
  if (typeof a.description === 'string' && a.description.length > 0) out.description = a.description;

  const suggestions = convertSuggestions(a.suggestions);
  const templates = toStringArray(a.template);
  const generators = [];
  const fileExtensions = [];
  const fileNames = [];

  for (const gen of asArray(a.generators)) {
    if (!gen || typeof gen !== 'object') continue;
    if (gen.__filepaths) {
      templates.push('filepaths', 'folders');
      fileExtensions.push(...toStringArray(gen.extensions));
      fileNames.push(...toStringArray(gen.equals));
      continue;
    }
    if (gen.__keyValue) {
      if (Array.isArray(gen.keys)) {
        suggestions.push(...convertSuggestions(gen.keys));
      } else if (typeof gen.keys === 'function') {
        const name = gen.__genName || 'keyValue:keys';
        generators.push(name);
        skippedGenerators.add(name);
      }
      if (gen.kind === 'valueList' && Array.isArray(gen.values)) {
        suggestions.push(...convertSuggestions(gen.values));
      }
      continue;
    }
    if (gen.template) {
      templates.push(...toStringArray(gen.template));
    }
    if (gen.script || gen.custom || gen.postProcess) {
      const name = generatorLabel(gen);
      if (name) {
        generators.push(name);
        skippedGenerators.add(name);
      }
    }
  }

  if (suggestions.length > 0) out.suggestions = suggestions;
  const uniqTemplates = dedupeStrings(templates);
  if (uniqTemplates.length > 0) out.template = uniqTemplates;
  const uniqGenerators = dedupeStrings(generators);
  if (uniqGenerators.length > 0) out.generators = uniqGenerators;
  const uniqExts = dedupeStrings(fileExtensions);
  if (uniqExts.length > 0) out.fileExtensions = uniqExts;
  const uniqNames = dedupeStrings(fileNames);
  if (uniqNames.length > 0) out.fileNames = uniqNames;

  if (a.isOptional === true) out.isOptional = true;
  if (a.isVariadic === true) out.isVariadic = true;
  if (a.isCommand === true) out.isCommand = true;
  if (typeof a.loadSpec === 'string' && a.loadSpec.length > 0) {
    out.loadSpec = a.loadSpec;
  } else if (typeof a.loadSpec === 'function') {
    skippedGenerators.add('arg.loadSpec:fn');
  }
  return out;
}

function convertOption(o, skippedGenerators) {
  if (!o || typeof o !== 'object') return null;
  const names = toStringArray(o.name);
  if (names.length === 0) return null;
  const out = { name: names };
  if (typeof o.description === 'string' && o.description.length > 0) {
    out.description = o.description;
  }
  const args = asArray(o.args).map((a) => convertArg(a, skippedGenerators)).filter(Boolean);
  if (args.length > 0) out.args = args;
  if (o.isRepeatable === true || (typeof o.isRepeatable === 'number' && o.isRepeatable > 1)) {
    out.isRepeatable = true;
  }
  if (o.isPersistent === true) out.isPersistent = true;
  const exclusiveOn = toStringArray(o.exclusiveOn);
  if (exclusiveOn.length > 0) out.exclusiveOn = exclusiveOn;
  if (o.hidden === true) out.hidden = true;
  return out;
}

function convertSpecNode(node, skippedGenerators) {
  if (!node || typeof node !== 'object') return null;
  const names = toStringArray(node.name);
  const out = { name: names };
  if (typeof node.description === 'string' && node.description.length > 0) {
    out.description = node.description;
  }
  const subcommands = asArray(node.subcommands)
    .map((sc) => convertSpecNode(sc, skippedGenerators))
    .filter((sc) => sc && sc.name.length > 0);
  if (subcommands.length > 0) out.subcommands = subcommands;

  const options = asArray(node.options)
    .map((o) => convertOption(o, skippedGenerators))
    .filter(Boolean);
  if (options.length > 0) out.options = options;

  const args = asArray(node.args)
    .map((a) => convertArg(a, skippedGenerators))
    .filter(Boolean);
  if (args.length > 0) out.args = args;

  const additionalSuggestions = convertSuggestions(node.additionalSuggestions);
  if (additionalSuggestions.length > 0) out.additionalSuggestions = additionalSuggestions;

  if (typeof node.loadSpec === 'string' && node.loadSpec.length > 0) {
    out.loadSpec = node.loadSpec;
  } else if (typeof node.loadSpec === 'function') {
    skippedGenerators.add('loadSpec:fn');
  }
  if (typeof node.generateSpec === 'function') {
    out.hasGenerateSpec = true;
    skippedGenerators.add('generateSpec');
  }
  return out;
}

// Remove stale generated JSON files while preserving NOTICE.md or other docs.
mkdirSync(dstRoot, { recursive: true });
if (existsSync(dstRoot)) {
  for (const name of readdirSync(dstRoot)) {
    if (name.endsWith('.json')) {
      rmSync(join(dstRoot, name), { force: true });
    }
  }
}

const entries = discoverRegisteredSpecs();
const indexMap = {};
const reportSkipped = [];
let totalBytes = 0;
let converted = 0;

for (const { stem, file } of entries) {
  const mod = await import(pathToFileURL(file).href);
  // Tag exported generator maps (e.g. `export const gitGenerators = { commits: ..., ... }`).
  for (const [exportKey, exportVal] of Object.entries(mod)) {
    if (exportKey === 'default' || !exportVal || typeof exportVal !== 'object') continue;
    for (const [propKey, propVal] of Object.entries(exportVal)) {
      if (
        propVal &&
        typeof propVal === 'object' &&
        !propVal.__genName &&
        (propVal.script || propVal.custom || propVal.postProcess)
      ) {
        propVal.__genName = `${exportKey}.${propKey}`;
      }
    }
  }
  let spec = mod.default;
  if (typeof spec === 'function') {
    spec = spec();
  }
  if (!spec || typeof spec !== 'object') {
    throw new Error(`No default Fig.Spec exported from ${stem}`);
  }
  const skippedGenerators = new Set();
  const jsonObj = convertSpecNode(spec, skippedGenerators);
  if (jsonObj.name.length === 0) {
    jsonObj.name = [stem];
  }
  const text = JSON.stringify(jsonObj);
  writeFileSync(join(dstRoot, `${stem}.json`), text, 'utf8');
  totalBytes += Buffer.byteLength(text, 'utf8');
  converted += 1;

  // Register stem and every declared spec name (lowercased) in index.json.
  indexMap[stem.toLowerCase()] = stem;
  for (const n of jsonObj.name) {
    indexMap[n.toLowerCase()] = stem;
  }
  if (skippedGenerators.size > 0) {
    reportSkipped.push([stem, [...skippedGenerators].sort()]);
  }
}

// Deterministic key ordering in index.json.
const sortedIndex = Object.fromEntries(
  Object.entries(indexMap).sort(([a], [b]) => a.localeCompare(b))
);
writeFileSync(join(dstRoot, 'index.json'), JSON.stringify(sortedIndex, null, 2) + '\n', 'utf8');

console.log(`Converted ${converted} specs (${(totalBytes / 1024).toFixed(1)} KB total) into ${dstRoot}`);
console.log(`Index entries: ${Object.keys(sortedIndex).length}`);
console.log(`Specs with dynamic generators (${reportSkipped.length}):`);
for (const [stem, gens] of reportSkipped) {
  console.log(`  ${stem}: ${gens.join(', ')}`);
}
