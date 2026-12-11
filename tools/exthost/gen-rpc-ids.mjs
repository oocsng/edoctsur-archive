// Usage: node gen-rpc-ids.mjs <code-oss dir> > rpc-ids.json
// Prints {"main": {sid: nid}, "extHost": {sid: nid}} from the compiled extHost.protocol.js.
import { pathToFileURL } from 'node:url';
import path from 'node:path';

const root = process.argv[2];
if (!root) { console.error('usage: gen-rpc-ids.mjs <code-oss dir>'); process.exit(2); }
const mod = await import(pathToFileURL(path.resolve(root, 'out/vs/workbench/api/common/extHost.protocol.js')).href);

const table = (ctx) => Object.fromEntries(Object.values(ctx).map((p) => [p.sid, p.nid]));
console.log(JSON.stringify({ main: table(mod.MainContext), extHost: table(mod.ExtHostContext) }, null, 2));
