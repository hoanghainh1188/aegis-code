-- Row-Level Security between tenants (#832): a second wall behind the
-- `WHERE tenant_id = …` of the store's queries. A transaction run for one
-- tenant (`Store::for_tenant`) sets `app.tenant_id` and switches to the
-- role `aegis_tenant`; Postgres then shows and accepts only that tenant's
-- rows, even from a query that forgot its `WHERE`.
--
-- Without `app.tenant_id` (the worker, webhooks, platform admins) every
-- row stays visible, as before: this step guards the tenant-scoped paths
-- only, and turning the unset case into a refusal is its own issue.
--
-- Why a role: the platform's user is often the tables' owner or, with the
-- compose and Helm PostgreSQL, a superuser, and a superuser skips every
-- policy. `aegis_tenant` is neither, so the policies hold for it. Roles
-- belong to the whole server: it is made once and shared by every
-- database there. Making it needs CREATEROLE (docs/runbook).
--
-- Expand only: an older server never sets `app.tenant_id` and so sees
-- every row, as the policies let it.

DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'aegis_tenant') THEN
        CREATE ROLE aegis_tenant NOLOGIN NOSUPERUSER NOBYPASSRLS;
    END IF;
EXCEPTION
    -- Another database on the server made it at the same moment.
    WHEN duplicate_object OR unique_violation THEN NULL;
END
$$;

-- The platform's user may switch to it; a superuser may already.
DO $$
BEGIN
    IF NOT (SELECT rolsuper FROM pg_roles WHERE rolname = current_user)
       AND NOT pg_has_role(current_user, 'aegis_tenant', 'MEMBER') THEN
        GRANT aegis_tenant TO CURRENT_USER;
    END IF;
EXCEPTION
    WHEN duplicate_object OR unique_violation THEN NULL;
END
$$;

GRANT USAGE ON SCHEMA public TO aegis_tenant;
GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO aegis_tenant;
GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO aegis_tenant;
-- And the tables later migrations add.
ALTER DEFAULT PRIVILEGES IN SCHEMA public
    GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO aegis_tenant;
ALTER DEFAULT PRIVILEGES IN SCHEMA public
    GRANT USAGE, SELECT ON SEQUENCES TO aegis_tenant;

-- The tenant the current transaction runs for; NULL when none was set.
-- `current_setting` gives '' once a transaction that set it has ended.
CREATE FUNCTION aegis_tenant() RETURNS bigint
LANGUAGE sql STABLE PARALLEL SAFE AS $$
    SELECT nullif(current_setting('app.tenant_id', true), '')::bigint
$$;

-- Whether `repo` belongs to the current tenant; read through `repos`'
-- own policy.
CREATE FUNCTION aegis_tenant_repo(repo bigint) RETURNS boolean
LANGUAGE sql STABLE PARALLEL SAFE AS $$
    SELECT EXISTS (SELECT 1 FROM repos r WHERE r.id = repo AND r.tenant_id = aegis_tenant())
$$;

-- Tables that carry the tenant themselves. FORCE: the tables' owner is
-- held to the policies too.
ALTER TABLE repos ENABLE ROW LEVEL SECURITY;
ALTER TABLE repos FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON repos
    USING (aegis_tenant() IS NULL OR tenant_id = aegis_tenant());

ALTER TABLE tenant_admins ENABLE ROW LEVEL SECURITY;
ALTER TABLE tenant_admins FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON tenant_admins
    USING (aegis_tenant() IS NULL OR tenant_id = aegis_tenant());

-- An installation not yet bound to a tenant is no tenant's.
ALTER TABLE github_installations ENABLE ROW LEVEL SECURITY;
ALTER TABLE github_installations FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON github_installations
    USING (aegis_tenant() IS NULL OR tenant_id = aegis_tenant());

-- Tables that know their tenant through their repo. A row of `audit_log`
-- or `webhook_events` with no repo is the platform's, no tenant's.
DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY[
        'apm_anomalies', 'audit_log', 'jobs', 'repo_clones', 'repo_memories',
        'repo_preflights', 'repo_roles', 'sonar_warnings',
        'upgrade_campaign_consumers', 'webhook_events'
    ] LOOP
        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE %I FORCE ROW LEVEL SECURITY', t);
        EXECUTE format(
            'CREATE POLICY tenant_isolation ON %I '
            'USING (aegis_tenant() IS NULL OR aegis_tenant_repo(repo_id))',
            t
        );
    END LOOP;
END
$$;
