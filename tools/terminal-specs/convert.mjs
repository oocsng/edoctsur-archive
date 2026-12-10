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

// Tag `const foo: Fig.Generator = {`, `Record<string, Fig.Generator> = { ... }`, and factory forms
// so generator variable/property names survive runtime evaluation.
function annotateGeneratorRecordEntries(tsSource) {
  const re = /(?:export\s+)?const\s+[A-Za-z_$][\w$]*\s*:\s*Record<\s*string\s*,\s*Fig\.Generator\s*>\s*=\s*\{/g;
  let out = '';
  let lastIdx = 0;
  let match;
  while ((match = re.exec(tsSource)) !== null) {
    const openBrace = match.index + match[0].length - 1;
    // Walk top-level properties (depth === 1) inside this Record object literal.
    let i = openBrace + 1;
    let depth = 1;
    let inStr = null;
    let escaped = false;
    let inLineComment = false;
    let inBlockComment = false;
    let segStart = lastIdx;
    const chunks = [];
    while (i < tsSource.length && depth > 0) {
      const ch = tsSource[i];
      const next = tsSource[i + 1];
      if (inLineComment) {
        if (ch === '\n') inLineComment = false;
        i++;
        continue;
      }
      if (inBlockComment) {
        if (ch === '*' && next === '/') {
          inBlockComment = false;
          i += 2;
        } else {
          i++;
        }
        continue;
      }
      if (inStr) {
        if (escaped) {
          escaped = false;
        } else if (ch === '\\') {
          escaped = true;
        } else if (ch === inStr) {
          inStr = null;
        }
        i++;
        continue;
      }
      if (ch === '/' && next === '/') {
        inLineComment = true;
        i += 2;
        continue;
      }
      if (ch === '/' && next === '*') {
        inBlockComment = true;
        i += 2;
        continue;
      }
      if (ch === '"' || ch === "'" || ch === '`') {
        inStr = ch;
        i++;
        continue;
      }
      if (depth === 1) {
        const keyMatch = tsSource.slice(i).match(/^([A-Za-z_$][\w$]*)\s*:\s*\{/);
        if (keyMatch) {
          const keyName = keyMatch[1];
          const valBrace = i + keyMatch[0].length - 1;
          chunks.push(tsSource.slice(segStart, valBrace + 1));
          chunks.push(` __genName: "${keyName}", `);
          segStart = valBrace + 1;
          depth++;
          i = valBrace + 1;
          continue;
        }
      }
      if (ch === '{') depth++;
      else if (ch === '}') depth--;
      i++;
    }
    chunks.push(tsSource.slice(segStart, i));
    out += chunks.join('');
    lastIdx = i;
    re.lastIndex = i;
  }
  out += tsSource.slice(lastIdx);
  return out;
}

function annotateGeneratorNames(tsSource) {
  let out = annotateGeneratorRecordEntries(tsSource);
  out = out.replace(
    /((?:export\s+)?const\s+([A-Za-z_$][\w$]*)\s*:\s*Fig\.Generator\s*=\s*)\{/g,
    '$1{ __genName: "$2", '
  );
  // Parameterized targetGenerator({ kind }) factory (e.g. cargo.ts:161-163).
  out = out.replace(
    /((?:export\s+)?const\s+(targetGenerator)\s*:\s*\(\s*\{\s*kind\s*\}\s*:[^=]*\)\s*=>\s*Fig\.Generator\s*=\s*\(\s*\{\s*kind,?\s*\}\s*\)\s*=>\s*\(\s*)\{/g,
    '$1{ __genName: kind ? "$2:" + kind : "$2", '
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

function convertTrigger(trigger) {
  if (typeof trigger === 'string') return trigger;
  if (typeof trigger === 'function') return { on: 'fn' };
  if (trigger && typeof trigger === 'object') {
    if (trigger.on === 'threshold' && typeof trigger.length === 'number') {
      return { on: 'threshold', length: trigger.length };
    }
    if (trigger.on === 'match') {
      const strings = toStringArray(trigger.string);
      if (strings.length > 0) return { on: 'match', string: strings };
    }
    if (trigger.on === 'change') {
      return { on: 'change' };
    }
  }
  return undefined;
}

function convertCache(cache) {
  if (!cache || typeof cache !== 'object') return undefined;
  const out = {};
  if (typeof cache.ttl === 'number') out.ttl = cache.ttl;
  if (cache.strategy === 'max-age' || cache.strategy === 'stale-while-revalidate') {
    out.strategy = cache.strategy;
  }
  if (typeof cache.cacheByDirectory === 'boolean') out.cacheByDirectory = cache.cacheByDirectory;
  if (typeof cache.cacheKey === 'string' && cache.cacheKey.length > 0) out.cacheKey = cache.cacheKey;
  return Object.keys(out).length > 0 ? out : undefined;
}

function convertGenerator(gen, stem, pathParts, idx, total) {
  let id;
  if (typeof gen.__genName === 'string' && gen.__genName.length > 0) {
    id = `${stem}:${gen.__genName}`;
  } else if (
    stem === 'git' &&
    Array.isArray(gen.script) &&
    gen.script.length === 4 &&
    gen.script[0] === 'git' &&
    gen.script[1] === 'config' &&
    gen.script[2] === '--get-regexp' &&
    gen.script[3] === '.*'
  ) {
    id = 'git:gitGenerators.configKeys';
  } else {
    id = `${stem}:${pathParts.join(':')}${total > 1 ? `#${idx}` : ''}`;
  }

  const out = { id };

  if (Array.isArray(gen.script)) {
    const argv = gen.script.filter((x) => typeof x === 'string');
    if (argv.length > 0) out.script = argv;
  } else if (typeof gen.script === 'string' && gen.script.trim().length > 0) {
    out.script = gen.script;
  } else if (gen.script && typeof gen.script === 'object' && typeof gen.script.command === 'string') {
    const cmdObj = { command: gen.script.command };
    if (Array.isArray(gen.script.args)) {
      cmdObj.args = gen.script.args.filter((x) => typeof x === 'string');
    }
    if (typeof gen.script.timeout === 'number') {
      cmdObj.timeout = gen.script.timeout;
    }
    out.script = cmdObj;
  } else if (typeof gen.script === 'function') {
    out.scriptFn = gen.script.name && gen.script.name !== '' ? gen.script.name : 'script';
  }

  if (typeof gen.scriptTimeout === 'number') {
    out.scriptTimeout = gen.scriptTimeout;
  }
  if (typeof gen.splitOn === 'string' && gen.splitOn.length > 0) {
    out.splitOn = gen.splitOn;
  }
  if (typeof gen.postProcess === 'function') {
    out.postProcess = gen.postProcess.name && gen.postProcess.name !== '' ? gen.postProcess.name : 'postProcess';
  }
  if (typeof gen.custom === 'function') {
    out.custom = gen.custom.name && gen.custom.name !== '' ? gen.custom.name : 'custom';
  }

  const trigger = convertTrigger(gen.trigger);
  if (trigger !== undefined) out.trigger = trigger;

  if (typeof gen.getQueryTerm === 'string' && gen.getQueryTerm.length > 0) {
    out.getQueryTerm = gen.getQueryTerm;
  } else if (typeof gen.getQueryTerm === 'function') {
    out.getQueryTermFn = true;
  }

  const cache = convertCache(gen.cache);
  if (cache !== undefined) out.cache = cache;

  const tmpls = toStringArray(gen.template);
  if (tmpls.length > 0) out.template = tmpls;

  return out;
}

function convertArg(a, skippedGenerators, stem, pathParts) {
  if (!a || typeof a !== 'object') return null;
  const out = {};
  if (typeof a.name === 'string' && a.name.length > 0) out.name = a.name;
  if (typeof a.description === 'string' && a.description.length > 0) out.description = a.description;

  const suggestions = convertSuggestions(a.suggestions);
  const templates = toStringArray(a.template);
  const generators = [];
  const fileExtensions = [];
  const fileNames = [];

  const rawGens = asArray(a.generators).filter((g) => g && typeof g === 'object');
  const dynamicGens = rawGens.filter((g) => !g.__filepaths && !g.__keyValue && (g.script || g.custom || g.postProcess));
  let dynIdx = 0;

  for (const gen of rawGens) {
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
        const id = gen.__genName ? `${stem}:${gen.__genName}` : `${stem}:keyValue:keys`;
        generators.push({ id, custom: 'keyValue:keys' });
        skippedGenerators.add(id);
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
      const conv = convertGenerator(gen, stem, pathParts, dynIdx, dynamicGens.length);
      dynIdx += 1;
      generators.push(conv);
      skippedGenerators.add(conv.id);
    }
  }

  if (suggestions.length > 0) out.suggestions = suggestions;
  const uniqTemplates = dedupeStrings(templates);
  if (uniqTemplates.length > 0) out.template = uniqTemplates;
  if (generators.length > 0) {
    // Dedupe identical generator objects by JSON serialization.
    const seen = new Set();
    const uniq = [];
    for (const g of generators) {
      const key = JSON.stringify(g);
      if (!seen.has(key)) {
        seen.add(key);
        uniq.push(g);
      }
    }
    out.generators = uniq;
  }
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
  if (a.parserDirectives && typeof a.parserDirectives === 'object') {
    const pd = {};
    if (typeof a.parserDirectives.alias === 'string' && a.parserDirectives.alias.length > 0) {
      pd.alias = a.parserDirectives.alias;
    } else if (typeof a.parserDirectives.alias === 'function') {
      pd.aliasFn = `${stem}:${pathParts.length > 0 ? pathParts.join(':') : 'alias'}`;
    }
    if (Object.keys(pd).length > 0) {
      out.parserDirectives = pd;
    }
  }
  return out;
}

function convertOption(o, skippedGenerators, stem, pathParts) {
  if (!o || typeof o !== 'object') return null;
  const names = toStringArray(o.name);
  if (names.length === 0) return null;
  const out = { name: names };
  if (typeof o.description === 'string' && o.description.length > 0) {
    out.description = o.description;
  }
  const optName = names[names.length - 1];
  const args = asArray(o.args)
    .map((a) => convertArg(a, skippedGenerators, stem, [...pathParts, optName]))
    .filter(Boolean);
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

function convertSpecNode(node, skippedGenerators, stem, pathParts = []) {
  if (!node || typeof node !== 'object') return null;
  const names = toStringArray(node.name);
  const out = { name: names };
  if (typeof node.description === 'string' && node.description.length > 0) {
    out.description = node.description;
  }
  const subcommands = asArray(node.subcommands)
    .map((sc) => {
      const scNames = toStringArray(sc?.name);
      const scSeg = scNames[0] || 'sub';
      return convertSpecNode(sc, skippedGenerators, stem, [...pathParts, scSeg]);
    })
    .filter((sc) => sc && sc.name.length > 0);
  if (subcommands.length > 0) out.subcommands = subcommands;

  const options = asArray(node.options)
    .map((o) => convertOption(o, skippedGenerators, stem, pathParts))
    .filter(Boolean);
  if (options.length > 0) out.options = options;

  const args = asArray(node.args)
    .map((a) => convertArg(a, skippedGenerators, stem, pathParts))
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
    skippedGenerators.add(`${stem}:generateSpec`);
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
  const jsonObj = convertSpecNode(spec, skippedGenerators, stem, []);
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
