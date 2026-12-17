-- kpi_records after #877 with a scope (kpi_rows_scoped): the ledgers of the jobs of repos
-- `$1` (all when NULL) created from `$2` (any time when NULL).
PREPARE kpi(bigint[], timestamptz) AS
SELECT j.ledger_key,
       r.record,
       EXISTS (SELECT 1 FROM ledger_events e
               WHERE e.ledger_key = j.ledger_key
                 AND e.kind IN ('finished', 'reviewed')
                 AND (r.ledger_key IS NULL OR e.recorded_at > r.updated_at)) AS stale,
       j.repo_id, p.slug, p.language, t.slug AS tenant, j.source, j.created_at,
       root.ledger_key AS review_of, j.review_round, j.issue_ref, j.shadow,
       (SELECT max(u.ended_at) FROM runs u WHERE u.job_id = j.id) AS ended_at
FROM jobs j
JOIN repos p ON p.id = j.repo_id
LEFT JOIN tenants t ON t.id = p.tenant_id
LEFT JOIN issue_records r ON r.ledger_key = j.ledger_key
LEFT JOIN jobs root ON root.id = j.review_of
WHERE ($1::bigint[] IS NULL OR j.repo_id = ANY($1))
  AND ($2::timestamptz IS NULL OR j.created_at >= $2)
  AND EXISTS (SELECT 1 FROM ledger_events e WHERE e.ledger_key = j.ledger_key)
ORDER BY j.ledger_key;
