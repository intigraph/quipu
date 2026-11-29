// Actual built Database API: no JS projection or substitute applier.
const assert = require('node:assert/strict');
const test = require('node:test');
const path = require('node:path');
const bundle = path.resolve(process.argv[2] || path.join(__dirname, 'pkg-node'));
const { Database } = require(path.join(bundle, 'quipu_wasm_explorer.js'));
const max = 16 * 1024 * 1024;
const expected = JSON.stringify({ store_id: 'retention-source', log_epoch: 'epoch-one', scope: 'local-test/all' });
const source = { store_id: 'retention-source', log_epoch: 'epoch-one' };
function frame(tx, entity) {
  return JSON.stringify({source, since: tx - 1, next_tx: tx, watermark_tx: tx,
    capture: 'old_and_new_values', records: [{tx, sequence: 0, timestamp: '2026-11-28T00:00:00Z',
      actor: null, source: null, op: 'assert', graph: 'ROOT', entity,
      attribute: 'urn:retained:value', value: 'kept', valid_from: '2026-11-28T00:00:00Z', valid_to: null}]});
}
function seeded() {
  const db = new Database();
  assert.equal(JSON.parse(db.replicaApplyFrame('quipu.changes', frame(1, 'urn:retained:one'), 1)).kind, 'applied');
  return db;
}
const read = db => db.invoke('quipu_query', JSON.stringify({query: 'SELECT ?s ?o WHERE { ?s <urn:retained:value> ?o } ORDER BY ?s'}));

test('actual WASM roundtrip preserves facts and cursor, remains read-only and stale, then catches up', () => {
  const db = seeded();
  const before = read(db), progress = db.replicaProgress();
  const snapshot = db.replicaExportSnapshot(expected, max);
  const bytes = snapshot.bytes(), receipt = snapshot.receipt();
  assert(bytes instanceof Uint8Array);
  db.free(); snapshot.free();
  const reopened = Database.replicaOpenSnapshot(bytes, receipt, expected, max);
  assert.equal(read(reopened), before);
  assert.equal(reopened.replicaProgress(), progress);
  assert.deepEqual(JSON.parse(reopened.replicaFreshness(2)), {source_tx: 1, last_frame_age_ms: null, coverage: null, staleness_bound_ms: null, bounded: false});
  assert.throws(() => reopened.invoke('quipu_knot', '{}'), /read_only_replica/);
  assert.equal(JSON.parse(reopened.replicaApplyFrame('quipu.changes', frame(1, 'urn:retained:one'), 3)).kind, 'duplicate');
  assert.equal(JSON.parse(reopened.replicaApplyFrame('quipu.changes', frame(2, 'urn:retained:two'), 4)).kind, 'applied');
  assert.notEqual(read(reopened), before);
  assert.equal(JSON.parse(reopened.replicaFreshness(5)).bounded, false);
  // Simulated rejected persistence update: old entire pair remains usable.
  const old = Database.replicaOpenSnapshot(bytes, receipt, expected, max);
  assert.equal(read(old), before);
  old.free(); reopened.free();
});

test('actual WASM failed first export leaves scope available for a successful retry', () => {
  const db = seeded(), before = read(db), progress = db.replicaProgress();
  assert.throws(() => db.replicaExportSnapshot(expected, 1), /byte limit/);
  const other = JSON.stringify({...JSON.parse(expected), scope: 'different-retention-scope'});
  const snap = db.replicaExportSnapshot(other, max);
  const reopened = Database.replicaOpenSnapshot(snap.bytes(), snap.receipt(), other, max);
  assert.equal(read(reopened), before);
  assert.equal(reopened.replicaProgress(), progress);
  assert.throws(() => db.replicaExportSnapshot(expected, max), /relabelled/);
  reopened.free(); snap.free(); db.free();
});

test('actual WASM rejects corrupted, truncated, oversized and wrong-identity snapshots', () => {
  const db = seeded(), snap = db.replicaExportSnapshot(expected, max);
  const bytes = snap.bytes(), receipt = snap.receipt();
  for (const field of ['store_id', 'log_epoch', 'scope']) {
    const wrong = JSON.parse(expected); wrong[field] = 'wrong';
    assert.throws(() => Database.replicaOpenSnapshot(bytes, receipt, JSON.stringify(wrong), max));
  }
  const corrupt = bytes.slice(); corrupt[100] ^= 1;
  assert.throws(() => Database.replicaOpenSnapshot(corrupt, receipt, expected, max));
  assert.throws(() => Database.replicaOpenSnapshot(bytes.slice(0, 100), receipt, expected, max));
  assert.throws(() => Database.replicaOpenSnapshot(bytes, receipt, expected, 100));
  assert.throws(() => Database.replicaOpenSnapshot(new Uint8Array(65 * 1024 * 1024), receipt, expected, 65 * 1024 * 1024), /byte limit/);
  assert.throws(() => db.replicaExportSnapshot(expected, 1));
  db.free(); snap.free();
});

test('actual WASM refuses export while a chunk is buffered', () => {
  const db = seeded();
  const begin = JSON.stringify({since: 1, source_tx: 2, parts: 1, records: 1, digest: 'pending'});
  assert.equal(JSON.parse(db.replicaApplyFrame('quipu.changes.begin', begin, 2)).kind, 'buffered');
  assert.throws(() => db.replicaExportSnapshot(expected, max), /boundary/);
  db.free();
});
