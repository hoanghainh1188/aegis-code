-- Row-Level Security by a set of tenants (#847). A request is held to
-- every tenant its user may act in: the tenants it administers and those
-- of the repos it has a role in. So the policies of #832 read
-- `app.tenant_ids` (an array, '{1,2}') instead of one `app.tenant_id`.
-- Expand only: a server of #832 that sets `app.tenant_id` is still held
-- to that one tenant; with neither set, every row stays visible.

-- The tenants the current session works for; NULL when none was set,
-- '{}' (no tenant at all) for a user with no rights anywhere.
CREATE FUNCTION aegis_tenants() RETURNS bigint[]
LANGUAGE sql STABLE PARALLEL SAFE AS $$
    SELECT coalesce(
        nullif(current_setting('app.tenant_ids', true), '')::bigint[],
        CASE WHEN aegis_tenant() IS NOT NULL THEN ARRAY[aegis_tenant()] END
    )
$$;

CREATE OR REPLACE FUNCTION aegis_tenant_repo(repo bigint) RETURNS boolean
LANGUAGE sql STABLE PARALLEL SAFE AS $$
    SELECT EXISTS (
        SELECT 1 FROM repos r WHERE r.id = repo AND r.tenant_id = ANY (aegis_tenants())
    )
$$;

ALTER POLICY tenant_isolation ON repos
    USING (aegis_tenants() IS NULL OR tenant_id = ANY (aegis_tenants()));
ALTER POLICY tenant_isolation ON tenant_admins
    USING (aegis_tenants() IS NULL OR tenant_id = ANY (aegis_tenants()));
ALTER POLICY tenant_isolation ON github_installations
    USING (aegis_tenants() IS NULL OR tenant_id = ANY (aegis_tenants()));

DO $$
DECLARE
    t text;
BEGIN
    FOREACH t IN ARRAY ARRAY[
        'apm_anomalies', 'audit_log', 'jobs', 'repo_clones', 'repo_memories',
        'repo_preflights', 'repo_roles', 'sonar_warnings',
        'upgrade_campaign_consumers', 'webhook_events'
    ] LOOP
        EXECUTE format(
            'ALTER POLICY tenant_isolation ON %I '
            'USING (aegis_tenants() IS NULL OR aegis_tenant_repo(repo_id))',
            t
        );
    END LOOP;
END
$$;

-- What a tenant's user does to the platform itself (a token made, a
-- session ended) is audited with no repo: written, yet not read back.
ALTER POLICY tenant_isolation ON audit_log
    USING (aegis_tenants() IS NULL OR aegis_tenant_repo(repo_id))
    WITH CHECK (aegis_tenants() IS NULL OR repo_id IS NULL OR aegis_tenant_repo(repo_id));
