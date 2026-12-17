-- #877 synthetic history for kpi_records: :tenants tenants x 10 repos,
-- :jobs jobs spread over the last two years (defaults 20 and 60000), each
-- with its ledger of 15 events and one or two runs; 97 % of the ledgers
-- have a fresh record, 2 % a record older than their `finished` (a save
-- that failed: folded on read), 1 % none. Plus 3000 ledgers of CLI and
-- eval runs, outside jobs.
\if :{?tenants}
\else
\set tenants 20
\endif
\if :{?jobs}
\else
\set jobs 60000
\endif

SELECT setseed(0.877);

INSERT INTO tenants (slug, name)
SELECT 'tenant-' || t, 'Tenant ' || t FROM generate_series(2, :tenants) t;

INSERT INTO repos (slug, url, default_branch, language, mode, tenant_id)
SELECT 'repo-' || r, 'https://example.test/repo-' || r, 'main', 'rust', 'poc',
       (SELECT id FROM tenants ORDER BY id OFFSET ((r - 1) / 10) LIMIT 1)
  FROM generate_series(1, :tenants * 10) r;

CREATE TEMP TABLE bench_job AS
SELECT i, (SELECT array_agg(id ORDER BY id) FROM repos)[1 + (i % (:tenants * 10))] AS repo_id,
       now() - (random() * interval '730 days') AS created_at,
       random() AS luck
  FROM generate_series(1, :jobs) i;

INSERT INTO jobs (repo_id, issue_ref, ledger_key, source, status, outcome, created_at, updated_at)
SELECT repo_id, 'issue-' || i, 'job-' || i, 'github', 'done', 'pr_opened', created_at, created_at
  FROM bench_job;

INSERT INTO runs (job_id, attempt, status, started_at, ended_at)
SELECT j.id, a, 'finished', j.created_at, j.created_at + a * interval '20 minutes'
  FROM jobs j, generate_series(1, 2) a
 WHERE a = 1 OR j.id % 4 = 0;

-- Ledgers: 14 working events and `finished`, the last at the job's end.
INSERT INTO ledger_events (ledger_key, event, recorded_at)
SELECT 'job-' || b.i,
       jsonb_build_object('event', CASE WHEN e = 15 THEN 'finished' ELSE 'model_call' END,
                          'cost_usd', 0.01),
       b.created_at + e * interval '1 minute'
  FROM bench_job b, generate_series(1, 15) e;

INSERT INTO ledger_events (ledger_key, event, recorded_at)
SELECT 'cli-' || i,
       jsonb_build_object('event', CASE WHEN e = 15 THEN 'finished' ELSE 'model_call' END,
                          'cost_usd', 0.01),
       now() - interval '400 days' + e * interval '1 minute'
  FROM generate_series(1, 3000) i, generate_series(1, 15) e;

-- Records: fresh for most, saved before `finished` for 2 %, none for 1 %.
INSERT INTO issue_records (ledger_key, record, updated_at)
SELECT 'job-' || i, jsonb_build_object('issue_id', 'job-' || i, 'outcome', 'pr_opened'),
       CASE WHEN luck < 0.02 THEN created_at ELSE created_at + interval '1 hour' END
  FROM bench_job WHERE luck < 0.99;
INSERT INTO issue_records (ledger_key, record, updated_at)
SELECT 'cli-' || i, jsonb_build_object('issue_id', 'cli-' || i), now() - interval '399 days'
  FROM generate_series(1, 3000) i;

ANALYZE;
