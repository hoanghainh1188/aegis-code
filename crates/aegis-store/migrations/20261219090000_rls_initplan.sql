-- Row-Level Security policies that read the tenants once per query (#855).
-- The policies of #832, #847 and #848 called `aegis_tenants()` as a plain
-- expression: Postgres inlines it into each scan's filter and works it out
-- again on every row. On the memory vector query (100k rows) that added
-- half the query's time under the system scope
-- (docs/measurements/2026-12-15-vector-recall-100k.md).
--
-- `(SELECT aegis_tenants())` is a scalar subquery with no reference to the
-- row: Postgres runs it once, as an InitPlan, and every row compares with
-- its result. The tables that know their tenant through `repo_id` stop
-- calling `aegis_tenant_repo(repo_id)`, an EXISTS per row, and test
-- `repo_id` against the tenants' repos, hashed once per query, as #848's
-- tables already did.
--
-- The rules are unchanged: NULL (system scope, or no scope outside strict
-- mode) lets every row through, '{}' none, an array only those tenants'
-- rows; a row with no repo is no tenant's. `= ANY (x::bigint[])`: a bare
-- `= ANY ((SELECT …))` would compare with each row of the subquery, not
-- with the elements of its one array.

-- Tables that carry the tenant themselves.
DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY['repos', 'tenant_admins', 'github_installations'] LOOP
        EXECUTE format(
            'ALTER POLICY tenant_isolation ON %I USING ('
            '(SELECT aegis_tenants()) IS NULL '
            'OR tenant_id = ANY (((SELECT aegis_tenants()))::bigint[]))',
            t
        );
    END LOOP;
END
$$;

-- Tables that know their tenant through their repo: #832's (`repo_id` of
-- their own) and #848's (`repo_id` kept by a trigger).
DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY[
        'apm_anomalies', 'audit_log', 'jobs', 'repo_clones', 'repo_memories',
        'repo_preflights', 'repo_roles', 'sonar_warnings',
        'upgrade_campaign_consumers', 'webhook_events',
        'runs', 'job_patches', 'job_approvals', 'job_diagnoses', 'job_revisions',
        'job_dependencies', 'job_recalled_memories', 'feature_plans',
        'feature_restacks', 'webhook_deliveries', 'ledger_events',
        'job_checkpoints', 'issue_records', 'repo_memory_embeddings'
    ] LOOP
        EXECUTE format(
            'ALTER POLICY tenant_isolation ON %I USING ('
            '(SELECT aegis_tenants()) IS NULL '
            'OR repo_id IN (SELECT id FROM repos '
            'WHERE tenant_id = ANY (((SELECT aegis_tenants()))::bigint[])))',
            t
        );
    END LOOP;
END
$$;

-- What a tenant's user does to the platform itself (a token made, a
-- session ended) is audited with no repo: written, yet not read back.
ALTER POLICY tenant_isolation ON audit_log
    WITH CHECK (
        (SELECT aegis_tenants()) IS NULL
        OR repo_id IS NULL
        OR repo_id IN (SELECT id FROM repos
                        WHERE tenant_id = ANY (((SELECT aegis_tenants()))::bigint[]))
    );
