// Lets Node import Code-OSS's compiled modules: stylesheet imports become empty modules.
// Use: node --import ./tools/golden/css-hook.mjs script.mjs
import { register } from 'node:module';
register('data:text/javascript,' + encodeURIComponent(`
export async function load(url, context, next) {
  if (url.endsWith('.css')) return { format: 'module', source: 'export default {};', shortCircuit: true };
  return next(url, context);
}`));
