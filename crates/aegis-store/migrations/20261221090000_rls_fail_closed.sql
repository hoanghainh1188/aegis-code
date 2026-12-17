-- Row-Level Security fails closed (#852), the contract of #849's expand.
-- Until now a session that set neither its tenants (`app.tenant_ids`,
-- `app.tenant_id`) nor `app.scope = 'system'` was unscoped and still saw
-- every row, so that a server of the release before #849, which sets no
-- scope, kept working after a rollback; `app.rls_strict = 'on'` refused it
-- ahead of time.
--
-- From here an unscoped session sees no row, whatever `app.rls_strict`
-- says: the switch is gone. A server of a release before #849 no longer
-- works against this database: do not roll back past #849 once this has
-- run (docs/runbook/README.md).
--
-- The policies are unchanged: NULL (the system scope) lets every row
-- through, '{}' none, an array only those tenants' rows.

CREATE OR REPLACE FUNCTION aegis_tenants() RETURNS bigint[]
LANGUAGE sql STABLE PARALLEL SAFE AS $$
    SELECT coalesce(
        nullif(current_setting('app.tenant_ids', true), '')::bigint[],
        CASE WHEN aegis_tenant() IS NOT NULL THEN ARRAY[aegis_tenant()] END,
        CASE WHEN current_setting('app.scope', true) = 'system' THEN NULL ELSE '{}'::bigint[] END
    )
$$;
