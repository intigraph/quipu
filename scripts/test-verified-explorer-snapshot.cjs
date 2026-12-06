// Exercise the real binding and pack, including ownership after Explorer.free().
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { resolve, join } = require('node:path');
const { createHash } = require('node:crypto');
const { Explorer } = require(join(resolve(process.argv[2]), 'quipu_wasm_explorer.js'));
const pack = readFileSync(process.argv[3]);
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const query = 'SELECT ?s ?p ?o WHERE { ?s ?p ?o } LIMIT 1';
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
console.log('50/50 verified snapshots match; JS-owned bytes restore after free');
