-- Collapse existing duplicate current claims into `claim_owners`.
--
-- PROPOSAL ONLY. Do not run this against a production store without a
-- separate go-ahead. Take a backup first; the store must be stopped or the
-- statements run under the single writer.
--
-- A candidate is a current assertion written by an `episode:` source whose
-- (e, a, v, g) already has an EARLIER current row (smaller tx) that started no
-- later. It moves, unchanged (tx, valid_from), into `claim_owners`, which is
-- exactly what the write path now records for the same re-assertion. Rows of
-- other sources, rows with bounded validity and rows that start earlier than
-- the row they would join all stay in `facts`.
--
-- Dry run: the first statement alone counts the candidates.
-- Apply:   run the whole file in one transaction.

SELECT COUNT(*) AS candidates
FROM facts f JOIN transactions t ON t.id = f.tx
WHERE f.op = 1 AND f.valid_to IS NULL AND t.source LIKE 'episode:%'
  AND EXISTS (SELECT 1 FROM facts p
              WHERE p.g = f.g AND p.e = f.e AND p.a = f.a AND p.v = f.v
                AND p.op = 1 AND p.valid_to IS NULL
                AND p.tx < f.tx AND p.valid_from <= f.valid_from);

-- @apply
CREATE TEMP TABLE claim_owner_moves AS
SELECT f.rowid AS id, f.e, f.a, f.v, f.g, f.tx, f.valid_from
FROM facts f JOIN transactions t ON t.id = f.tx
WHERE f.op = 1 AND f.valid_to IS NULL AND t.source LIKE 'episode:%'
  AND EXISTS (SELECT 1 FROM facts p
              WHERE p.g = f.g AND p.e = f.e AND p.a = f.a AND p.v = f.v
                AND p.op = 1 AND p.valid_to IS NULL
                AND p.tx < f.tx AND p.valid_from <= f.valid_from);
INSERT OR IGNORE INTO claim_owners (e, a, v, g, tx, valid_from)
  SELECT e, a, v, g, tx, valid_from FROM claim_owner_moves;
DELETE FROM facts WHERE rowid IN (SELECT id FROM claim_owner_moves);
DROP TABLE claim_owner_moves;
