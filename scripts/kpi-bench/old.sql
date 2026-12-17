-- kpi_records as it was before #877, with an unused $2 so both take the
-- same parameters.
PREPARE kpi(bigint[], timestamptz) AS
WITH stale AS (
  SELECT DISTINCT e.ledger_key FROM ledger_events e
  LEFT JOIN issue_records r ON r.ledger_key = e.ledger_key
  WHERE e.kind IN ('finished', 'reviewed')
    AND (r.ledger_key IS NULL OR e.recorded_at > r.updated_at)
), keys AS (
  SELECT ledger_key FROM issue_records
  UNION SELECT ledger_key FROM stale
  UNION SELECT ledger_key FROM jobs
)
SELECT k.ledger_key,
       CASE WHEN s.ledger_key IS NULL THEN r.record END AS record,
       s.ledger_key IS NOT NULL AS stale,
       j.repo_id, p.slug, p.language, t.slug AS tenant, j.source, j.created_at,
       root.ledger_key AS review_of, j.review_round, j.issue_ref, j.shadow,
       (SELECT max(u.ended_at) FROM runs u WHERE u.job_id = j.id) AS ended_at
FROM keys k
LEFT JOIN stale s ON s.ledger_key = k.ledger_key
LEFT JOIN issue_records r ON r.ledger_key = k.ledger_key
LEFT JOIN jobs j ON j.ledger_key = k.ledger_key
LEFT JOIN repos p ON p.id = j.repo_id
LEFT JOIN tenants t ON t.id = p.tenant_id
LEFT JOIN jobs root ON root.id = j.review_of
WHERE ($1::bigint[] IS NULL OR j.repo_id = ANY($1))
  AND EXISTS (SELECT 1 FROM ledger_events e WHERE e.ledger_key = k.ledger_key)
  AND $2::timestamptz IS NOT DISTINCT FROM $2
ORDER BY k.ledger_key;
