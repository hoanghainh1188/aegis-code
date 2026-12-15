-- An explicit system context for Row-Level Security (#849). Every policy of
-- #832, #847 and #848 reads `aegis_tenants()`: NULL lets every row
-- through, an array holds the query to those tenants. Until now NULL meant
-- "no tenant set", so a path that forgot to set one saw every tenant.
--
-- From here the platform's own work (worker, webhooks, CLI, platform
-- admins) says so: `app.scope = 'system'`. A session with neither that nor
-- a tenant is unscoped:
--   * by default it still sees every row, as before (expand: an older
--     server sets no scope and must keep working);
--   * with `app.rls_strict = 'on'` it sees none, as every server will once
--     the contract migration lands. An operator may turn it on early with
--     `ALTER DATABASE … SET app.rls_strict = 'on'`; the tests run with it.

CREATE OR REPLACE FUNCTION aegis_tenants() RETURNS bigint[]
LANGUAGE sql STABLE PARALLEL SAFE AS $$
    SELECT coalesce(
        nullif(current_setting('app.tenant_ids', true), '')::bigint[],
        CASE WHEN aegis_tenant() IS NOT NULL THEN ARRAY[aegis_tenant()] END,
        CASE
            WHEN current_setting('app.scope', true) = 'system' THEN NULL
            WHEN current_setting('app.rls_strict', true) = 'on' THEN '{}'::bigint[]
        END
    )
$$;
