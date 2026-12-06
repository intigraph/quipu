// Exercise the real binding and pack, including ownership after Explorer.free().
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { resolve, join } = require('node:path');
const { createHash } = require('node:crypto');
const { Worker, isMainThread, parentPort, workerData } = require('node:worker_threads');
const { Explorer } = require(join(resolve(process.argv[2]), 'quipu_wasm_explorer.js'));
const pack = readFileSync(process.argv[3]);
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const query = 'SELECT ?s ?p ?o WHERE { ?s ?p ?o } LIMIT 1';
if (!isMainThread) {
  const { snapshot, report, before, expected } = workerData;
  assert.equal(digest(snapshot), expected, 'transferred snapshot changed');
  const restored = Explorer.restoreVerifiedSnapshot(snapshot, pack, 'snapshot acceptance', report);
  try { assert.equal(restored.query(query), before); }
  finally { restored.free(); }
  parentPort.postMessage('fresh engine restored');
} else {
  checkSnapshots();
}

function checkSnapshots() {
let explorer = Explorer.loadPendant(pack, 'snapshot acceptance', new Date().toISOString());
const report = explorer.loadReport();
const before = explorer.query(query);
let first;
try {
  let expected;
  for (let i = 0; i < 50; i++) {
    const bytes = explorer.verifiedSnapshot();
    assert(bytes instanceof Uint8Array);
    assert(bytes.length > 0);
    const actual = digest(bytes);
    if (i === 0) { first = bytes; expected = actual; }
    assert.equal(actual, expected, `snapshot ${i} changed`);
  }
} finally { explorer.free(); }
explorer = Explorer.restoreVerifiedSnapshot(first, pack, 'snapshot acceptance', report);
try { assert.equal(explorer.query(query), before); }
finally { explorer.free(); }
console.log(`50/50 verified snapshots match (${first.length} bytes); JS-owned bytes restore after free`);
// A new worker gives the consumer a fresh Wasm heap, as on a page reload.
// Transfer the retained JS allocation rather than copying another full image.
const worker = new Worker(__filename, {
  argv: process.argv.slice(2),
  workerData: { snapshot: first, report, before, expected: digest(first) },
  transferList: [first.buffer],
});
assert.equal(first.byteLength, 0, 'snapshot buffer was not transferred');
let restored = false;
worker.on('message', message => { restored = message === 'fresh engine restored'; });
worker.on('error', error => { throw error; });
worker.on('exit', code => {
  assert.equal(code, 0, 'fresh engine worker failed');
  assert(restored, 'fresh engine did not confirm restoration');
  console.log('transferred snapshot restores in a fresh Wasm engine');
});
}
