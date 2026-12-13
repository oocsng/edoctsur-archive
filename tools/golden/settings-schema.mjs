// Usage: node --import ./tools/golden/css-hook.mjs tools/golden/settings-schema.mjs <code-oss dir> <assets dir> <golden dir>
// Writes <assets dir>/settings/schema.json: the settings edoctsur reads, with Code-OSS's schema, display
// category and label, the Settings editor's table of contents and its Commonly Used list. Also records
// Code-OSS's SettingMatches (the Settings editor's local search) on sample queries into <golden dir>/settings_search.json.
import './dom-stub.mjs';
import { mkdirSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const [root, assetsDir, goldenDir] = process.argv.slice(2);
if (!root || !assetsDir || !goldenDir) {
  console.error('usage: settings-schema.mjs <code-oss dir> <assets dir> <golden dir>');
  process.exit(2);
}
const vs = (p) => import(pathToFileURL(resolve(root, 'out/vs', p)).href);

// Must match SUPPORTED_SETTINGS in crates/workbench/src/settings.rs.
const KEYS = [
  'editor.fontFamily', 'editor.fontSize', 'editor.lineHeight', 'editor.fontLigatures', 'editor.wordSeparators',
  'editor.quickSuggestions', 'editor.quickSuggestionsDelay', 'editor.acceptSuggestionOnEnter', 'editor.hover.delay',
  'editor.hover.above', 'editor.occurrencesHighlight', 'editor.occurrencesHighlightDelay', 'problems.sortOrder',
  'editor.find.loop', 'editor.find.seedSearchStringFromSelection', 'editor.semanticHighlighting.enabled', 'editor.formatOnSave',
  'files.participants.timeout', 'files.exclude',
  'extensions.allowed', 'extensions.autoUpdate', 'extensions.autoUpdateDelay', 'extensions.autoCheckUpdates', 'extensions.allowOpenInModalEditor',
  'workbench.colorTheme', 'workbench.iconTheme', 'workbench.commandPalette.history',
  'search.exclude', 'search.useIgnoreFiles', 'search.smartCase', 'search.searchOnType', 'search.searchOnTypeDebouncePeriod', 'search.maxResults',
  'terminal.integrated.fontFamily', 'terminal.integrated.fontSize', 'terminal.integrated.lineHeight', 'terminal.integrated.cursorStyle', 'terminal.integrated.cursorBlinking', 'terminal.integrated.scrollback', 'terminal.integrated.copyOnSelection', 'terminal.integrated.rightClickBehavior', 'terminal.integrated.wordSeparators', 'terminal.integrated.defaultProfile.windows', 'terminal.integrated.profiles.windows', 'terminal.integrated.useWslProfiles', 'terminal.integrated.cwd', 'terminal.integrated.commandsToSkipShell',
];
// Registered by modules that don't import under Node; copied from Code-OSS's sources.
const HAND = {
  'extensions.allowed': { type: 'object', default: '*', policy: { name: 'AllowedExtensions' }, markdownDescription: 'Specify a list of extensions that are allowed to use. This helps maintain a secure and consistent development environment by restricting the use of unauthorized extensions. For more information on how to configure this setting, please visit the [Configure Allowed Extensions](https://aka.ms/vscode/enterprise/extensions/allowed) section.' },
  'extensions.autoUpdate': { type: 'string', enum: ['on', 'off'], default: 'on', policy: { name: 'ExtensionsAutoUpdate' }, description: 'Controls the automatic update behavior of extensions. The updates are fetched from Open VSX.', enumDescriptions: ['Download and install updates automatically only for enabled extensions.', 'Extensions are not automatically updated.'] },
  'extensions.autoUpdateDelay': { type: 'number', default: 12, minimum: 0, policy: { name: 'ExtensionsAutoUpdateDelay' }, markdownDescription: 'Controls the delay in hours after an extension update is published before it is automatically installed. Only applies when `#extensions.autoUpdate#` is set to `on`. This delay helps avoid installing potentially problematic updates immediately after release.' },
  'extensions.autoCheckUpdates': { type: 'boolean', default: true, description: 'When enabled, automatically checks extensions for updates. If an extension has an update, it is marked as outdated in the Extensions view. The updates are fetched from Open VSX.' },
  'extensions.allowOpenInModalEditor': { type: 'boolean', default: false, description: 'Controls whether extensions and MCP servers open in a modal editor overlay.' },
  'editor.formatOnSave': { type: 'boolean', default: false, markdownDescription: 'Format a file on save. A formatter must be available and the editor must not be shutting down. When `#files.autoSave#` is set to `afterDelay`, the file will only be formatted when saved explicitly.' },
  'files.participants.timeout': { type: 'number', default: 60000, markdownDescription: 'Timeout in milliseconds after which file participants for create, rename, and delete are cancelled. Use `0` to disable participants.' },
  'workbench.commandPalette.history': { type: 'number', default: 50, minimum: 0, description: 'Controls the number of recently used commands to keep in history for the command palette. Set to 0 to disable command history.' },
  'problems.sortOrder': { type: 'string', enum: ['severity', 'position'], default: 'severity', description: 'Controls the order in which problems are navigated.', enumDescriptions: ['Navigate problems ordered by severity', 'Navigate problems ordered by position'] },
  'files.exclude': { type: 'object', default: { '**/.git': true, '**/.svn': true, '**/.hg': true, '**/.jj': true, '**/.DS_Store': true, '**/Thumbs.db': true }, markdownDescription: 'Configure [glob patterns](https://aka.ms/vscode-glob-patterns) for excluding files and folders. For example, the File Explorer decides which files and folders to show or hide based on this setting. Refer to the `#search.exclude#` setting to define search-specific excludes. Refer to the `#explorer.excludeGitIgnore#` setting for ignoring files based on your `.gitignore`.' },
};

const { Registry } = await vs('platform/registry/common/platform.js');
const { Extensions } = await vs('platform/configuration/common/configurationRegistry.js');
for (const m of ['editor/common/config/editorConfigurationSchema.js', 'workbench/contrib/search/browser/search.common.contribution.js',
  'workbench/services/themes/common/themeConfiguration.js', 'workbench/services/search/common/search.js', 'platform/files/common/files.js']) await vs(m);
// The terminal settings are registered by functions its contribution calls, not at import time.
const termPlatform = await vs('platform/terminal/common/terminalPlatformConfiguration.js');
termPlatform.registerTerminalPlatformConfiguration();
termPlatform.registerTerminalDefaultProfileConfiguration();
await (await vs('workbench/contrib/terminal/common/terminalConfiguration.js')).registerTerminalConfiguration(async () => []);
const { settingKeyToDisplayFormat } = await vs('workbench/contrib/preferences/browser/settingsTreeModels.js');
const { tocData, getCommonlyUsedData } = await vs('workbench/contrib/preferences/browser/settingsLayout.js');
const { resolveSettingsTree } = await vs('workbench/contrib/preferences/browser/settingsTree.js');
const { SettingMatches } = await vs('workbench/contrib/preferences/browser/preferencesSearch.js');
const { SettingMatchType } = await vs('workbench/services/preferences/common/preferences.js');

const props = Registry.as(Extensions.Configuration).getConfigurationProperties();
const schemaOf = (k) => HAND[k] ?? props[k] ?? (() => { throw new Error('no schema for ' + k); })();

function control(key, s) {
  if (key === 'workbench.colorTheme') return { kind: 'colorTheme' };
  if (key === 'workbench.iconTheme') return { kind: 'iconTheme' };
  if (key === 'terminal.integrated.defaultProfile.windows') return { kind: 'defaultProfile' };
  const t = Array.isArray(s.type) ? s.type[0] : s.type;
  if (s.anyOf || t === 'object' || t === 'array') return { kind: 'complex' };
  if (t === 'boolean') return { kind: 'bool' };
  if (t === 'number' || t === 'integer') return { kind: 'number', integer: t === 'integer', min: s.minimum ?? null, max: s.maximum ?? null };
  if (s.enum) {
    const md = !!s.markdownEnumDescriptions;
    const d = s.markdownEnumDescriptions ?? s.enumDescriptions ?? [];
    return { kind: 'enum', values: s.enum, descriptions: s.enum.map((_, i) => d[i] ?? ''), markdown: md };
  }
  if (t === 'string') return { kind: 'text' };
  throw new Error('no control for ' + key);
}

const settings = KEYS.map((key) => {
  const s = schemaOf(key);
  const { category, label } = settingKeyToDisplayFormat(key);
  const markdown = s.markdownDescription !== undefined;
  const policy = s.policy?.name;
  return { key, category, label, description: s.markdownDescription ?? s.description ?? '', markdown, default: s.default ?? null, control: control(key, s), ...(policy ? { policy } : {}), enum: s.enum };
});

const groups = [{ id: 'all', title: 'all', sections: [{ settings: settings.map((s) => ({ key: s.key, tags: [], description: [s.description], value: s.default })) }] }];
const { tree, leftoverSettings } = resolveSettingsTree(tocData, groups, undefined, { warn() {}, info() {}, trace() {} });
if (leftoverSettings.size) throw new Error('not in table of contents: ' + [...leftoverSettings].map((s) => s.key).join(', '));
const prune = (n) => {
  const children = (n.children ?? []).map(prune).filter(Boolean);
  const keys = (n.settings ?? []).map((s) => s.key);
  if (!children.length && !keys.length) return null;
  return { id: n.id, label: n.label, children, settings: keys };
};
const toc = (tree.children ?? []).map(prune).filter(Boolean);
const order = [];
const walk = (n) => { order.push(...n.settings); n.children.forEach(walk); };
toc.forEach(walk);
const commonlyUsed = getCommonlyUsedData(groups).settings.map((s) => s.key);

const out = {
  settings: settings.map(({ enum: _e, ...s }) => ({ ...s, order: order.indexOf(s.key) })),
  toc,
  commonlyUsed,
};
mkdirSync(resolve(assetsDir, 'settings'), { recursive: true });
writeFileSync(resolve(assetsDir, 'settings/schema.json'), JSON.stringify(out, null, 1) + '\n');

const QUERIES = ['font', 'font size', 'find', 'loop', 'seed', 'search', 'exclude', 'theme', 'color theme', 'delay', 'format on save',
  'ignore', 'suggest', 'history', 'editor.fontSize', 'fontsize', 'quick', 'semantic', 'max', 'xyz', 'smart', 'on', 'selection', 'word sep', 'files',
  'search exclude', 'seed search', 'loop font', 'font find', 'search delay', 'quick delay', 'format file', 'editor find', 'size font', 'theme icon color'];
const cases = [];
for (const query of QUERIES) {
  for (const s of settings) {
    const r = { startLineNumber: 1, startColumn: 1, endLineNumber: 1, endColumn: 1 };
    const description = s.description.split('\n');
    // Ranges only feed highlight positions, which edoctsur doesn't record.
    const setting = { key: s.key, description, tags: [], enum: s.enum, keyRange: r, valueRange: r, descriptionRanges: description.map(() => r) };
    const m = new SettingMatches(query, setting, true, { getValue: () => s.default });
    cases.push({ query, key: s.key, matchType: m.matchType, keyMatchScore: m.keyMatchScore });
  }
}
const types = Object.fromEntries(Object.entries(SettingMatchType).filter(([k]) => isNaN(Number(k))));
mkdirSync(goldenDir, { recursive: true });
writeFileSync(resolve(goldenDir, 'settings_search.json'), JSON.stringify({ matchTypes: types, cases }, null, 1) + '\n');
console.log(settings.length, 'settings,', toc.length, 'toc roots,', cases.length, 'search cases');
