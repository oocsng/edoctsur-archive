// Usage: node tools/exthost/encode-fixtures.mjs <code-oss dir> [out dir]
// Generates golden RPC wire fixtures (*.bin + *.json) from Code-OSS's compiled RPCProtocol.
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const root = process.argv[2];
if (!root) {
  console.error('usage: encode-fixtures.mjs <code-oss dir> [out dir]');
  process.exit(2);
}
const outDir = process.argv[3]
  ? path.resolve(process.argv[3])
  : path.resolve(path.dirname(new URL(import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, '$1')), '../../crates/exthost/fixtures');

const importCodeOss = (rel) => import(pathToFileURL(path.resolve(root, rel)).href);

const { RPCProtocol } = await importCodeOss('out/vs/workbench/services/extensions/common/rpcProtocol.js');
const { VSBuffer } = await importCodeOss('out/vs/base/common/buffer.js');
const { createProxyIdentifier, SerializableObjectWithBuffers } = await importCodeOss('out/vs/workbench/services/extensions/common/proxyIdentifier.js');
const { CancellationTokenSource } = await importCodeOss('out/vs/base/common/cancellation.js');

const TEXT = 'ti\u1EBFng vi\u1EC7t \u{1F980}';
const URI = 'file:///c%3A/fixture/a%20b.rs';

function makePair() {
  const sent = [];
  let listener = null;
  const proto = {
    send(buf) { sent.push(buf); },
    onMessage(fn) { listener = fn; return { dispose() { listener = null; } }; },
  };
  const rpc = new RPCProtocol(proto);
  return { rpc, sent, deliver: (buf) => listener(buf) };
}

const actor = createProxyIdentifier('FixtureActor');

// Side A sends requests (types 1..4) and Cancel (type 6).
const sender = makePair();
const proxy = sender.rpc.getProxy(actor);

const p1 = proxy.$reqJson(TEXT, URI);
const cts1 = new CancellationTokenSource();
const p2 = proxy.$reqJsonCancel(TEXT, cts1.token);
cts1.cancel();

const p3 = proxy.$reqMixed(
  TEXT,
  VSBuffer.fromByteArray([0, 1, 2, 255]),
  undefined,
  new SerializableObjectWithBuffers({ uri: URI, buf: VSBuffer.fromByteArray([0xde, 0xad, 0xbe, 0xef]) }),
);
const cts2 = new CancellationTokenSource();
const p4 = proxy.$reqMixedCancel(
  URI,
  VSBuffer.fromByteArray([10, 20]),
  undefined,
  new SerializableObjectWithBuffers({ label: TEXT, bin: VSBuffer.fromByteArray([7, 8]) }),
  cts2.token,
);

// Suppress unhandled rejections when we dispose sender.
for (const p of [p1, p2, p3, p4]) p.catch(() => {});

// Side B handles requests to emit Acknowledged (type 5) and all Reply* types (7..12).
const receiver = makePair();
receiver.rpc.set(actor, {
  $replyEmpty: () => undefined,
  $replyBuffer: () => VSBuffer.fromByteArray([1, 2, 3, 4]),
  $replyJson: () => ({ text: TEXT, uri: URI }),
  $replyJsonBuffers: () => new SerializableObjectWithBuffers({ label: TEXT, data: VSBuffer.fromByteArray([0xca, 0xfe]) }),
  $replyErrError: () => {
    const err = new Error(`boom: ${TEXT}`);
    err.stack = '';
    return Promise.reject(err);
  },
  $replyErrEmpty: () => Promise.reject(undefined),
});

const caller = makePair();
const rproxy = caller.rpc.getProxy(actor);
const replies = [
  ['reply_ok_empty', rproxy.$replyEmpty()],
  ['reply_ok_buffer', rproxy.$replyBuffer()],
  ['reply_ok_json', rproxy.$replyJson()],
  ['reply_ok_json_with_buffers', rproxy.$replyJsonBuffers()],
  ['reply_err_error', rproxy.$replyErrError()],
  ['reply_err_empty', rproxy.$replyErrEmpty()],
];
for (const [, p] of replies) p.catch(() => {});

// Deliver each request to receiver and collect ack + reply pairs.
const replyBins = {};
let ackBin = null;
for (let i = 0; i < replies.length; i++) {
  const [name] = replies[i];
  const before = receiver.sent.length;
  receiver.deliver(caller.sent[i]);
  await new Promise((r) => setImmediate(r));
  const produced = receiver.sent.slice(before);
  if (produced.length !== 2) {
    throw new Error(`expected ack + reply for ${name}, got ${produced.length}`);
  }
  if (!ackBin) ackBin = produced[0];
  replyBins[name] = produced[1];
}

const utf8 = (s) => Array.from(Buffer.from(s, 'utf8'));

const fixtures = [
  [
    'request_json',
    sender.sent[0],
    {
      type: 'Request',
      req: 1,
      rpc_id: actor.nid,
      method: '$reqJson',
      cancellable: false,
      args: { kind: 'Json', json: JSON.stringify([TEXT, URI]) },
    },
  ],
  [
    'request_json_cancel',
    sender.sent[1],
    {
      type: 'Request',
      req: 2,
      rpc_id: actor.nid,
      method: '$reqJsonCancel',
      cancellable: true,
      args: { kind: 'Json', json: JSON.stringify([TEXT]) },
    },
  ],
  [
    'cancel',
    sender.sent[2],
    { type: 'Cancel', req: 2 },
  ],
  [
    'request_mixed',
    sender.sent[3],
    {
      type: 'Request',
      req: 3,
      rpc_id: actor.nid,
      method: '$reqMixed',
      cancellable: false,
      args: {
        kind: 'Mixed',
        items: [
          { kind: 'String', bytes: utf8(JSON.stringify(TEXT)) },
          { kind: 'Buffer', bytes: [0, 1, 2, 255] },
          { kind: 'Undefined' },
          {
            kind: 'SerializedObjectWithBuffers',
            json: JSON.stringify({ uri: URI, buf: { '$$ref$$': 0 } }),
            buffers: [[0xde, 0xad, 0xbe, 0xef]],
          },
        ],
      },
    },
  ],
  [
    'request_mixed_cancel',
    sender.sent[4],
    {
      type: 'Request',
      req: 4,
      rpc_id: actor.nid,
      method: '$reqMixedCancel',
      cancellable: true,
      args: {
        kind: 'Mixed',
        items: [
          { kind: 'String', bytes: utf8(JSON.stringify(URI)) },
          { kind: 'Buffer', bytes: [10, 20] },
          { kind: 'Undefined' },
          {
            kind: 'SerializedObjectWithBuffers',
            json: JSON.stringify({ label: TEXT, bin: { '$$ref$$': 0 } }),
            buffers: [[7, 8]],
          },
        ],
      },
    },
  ],
  [
    'acknowledged',
    ackBin,
    { type: 'Acknowledged', req: 1 },
  ],
  [
    'reply_ok_empty',
    replyBins.reply_ok_empty,
    { type: 'ReplyOkEmpty', req: 1 },
  ],
  [
    'reply_ok_buffer',
    replyBins.reply_ok_buffer,
    { type: 'ReplyOkBuffer', req: 2, data: [1, 2, 3, 4] },
  ],
  [
    'reply_ok_json',
    replyBins.reply_ok_json,
    { type: 'ReplyOkJson', req: 3, json: JSON.stringify({ text: TEXT, uri: URI }) },
  ],
  [
    'reply_ok_json_with_buffers',
    replyBins.reply_ok_json_with_buffers,
    {
      type: 'ReplyOkJsonWithBuffers',
      req: 4,
      json: JSON.stringify({ label: TEXT, data: { '$$ref$$': 0 } }),
      buffers: [[0xca, 0xfe]],
    },
  ],
  [
    'reply_err_error',
    replyBins.reply_err_error,
    {
      type: 'ReplyErrError',
      req: 5,
      json: JSON.stringify({ $isError: true, name: 'Error', message: `boom: ${TEXT}`, stack: '', noTelemetry: false }),
    },
  ],
  [
    'reply_err_empty',
    replyBins.reply_err_empty,
    { type: 'ReplyErrEmpty', req: 6 },
  ],
];

fs.mkdirSync(outDir, { recursive: true });
for (const [name, buf, expected] of fixtures) {
  fs.writeFileSync(path.join(outDir, `${name}.bin`), buf.buffer);
  fs.writeFileSync(path.join(outDir, `${name}.json`), JSON.stringify(expected, null, 2) + '\n');
}

sender.rpc.dispose();
receiver.rpc.dispose();
caller.rpc.dispose();
cts1.dispose();
cts2.dispose();
console.log(`wrote ${fixtures.length} fixtures to ${outDir}`);
