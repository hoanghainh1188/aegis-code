#!/bin/sh
# #855: the RLS policies of the tables the memory query reads, as #832,
# #847 and #848 wrote them (old: aegis_tenants() and aegis_tenant_repo()
# worked out on every row) and as migration 20261219090000 leaves them
# (new: aegis_tenants() once per query, as an InitPlan, and the repo test
# hashed once). The production query (v3, #854) runs as the server runs
# it, role aegis_tenant, under three scopes:
#   system   app.scope = 'system' (the worker)
#   tenants  app.tenant_ids = every tenant (a web user with rights in all)
#   tenant   app.tenant_ids = the query repo's own tenant (a usual user)
# plus the superuser, which skips RLS, as the floor. Leaves the new
# policies in place. Usage: [DB=m829] scripts/vector-bench/rls-initplan.sh
set -eu
db=${DB:-m829}
B=postgres://postgres:aegis@127.0.0.1:${PORT:-55432}/$db
T="{$(psql "$B" -qAt -c "SELECT string_agg(id::text, ',') FROM tenants")}"

psql "$B" -q -v ON_ERROR_STOP=1 <<'SQL'
DROP TABLE IF EXISTS bench_query_tenant;
CREATE TABLE bench_query_tenant AS
    SELECT q.id AS qid, r.tenant_id FROM bench_query q JOIN repos r ON r.id = q.repo_id;
GRANT SELECT ON bench_query_tenant TO aegis_tenant;
-- bench_run, with app.tenant_ids set to each query repo's own tenant.
CREATE OR REPLACE FUNCTION bench_run_own(config text, md float8)
RETURNS void LANGUAGE plpgsql AS $$
DECLARE q record; s record; t0 timestamptz; ms float8; got bigint[];
BEGIN
    DELETE FROM bench_result r WHERE r.config = bench_run_own.config AND r.md = bench_run_own.md;
    FOR q IN SELECT b.*, t.tenant_id FROM bench_query b JOIN bench_query_tenant t ON t.qid = b.id ORDER BY b.id LOOP
        PERFORM set_config('app.tenant_ids', '{' || q.tenant_id || '}', false);
        SELECT * INTO s FROM bench_space WHERE name = q.space;
        FOR i IN 1..2 LOOP
            t0 := clock_timestamp();
            EXECUTE bench_query_sql(config, s.dims) INTO got USING q.repo_id, q.vec, s.model, md;
            ms := extract(epoch FROM clock_timestamp() - t0) * 1000;
        END LOOP;
        INSERT INTO bench_result VALUES (config, q.space, q.id, md, ms, coalesce(got, '{}'), NULL);
    END LOOP;
END $$;
SQL

run() {  # config, settings, function
  for md in 2.0 0.5; do
    psql "$B" -qAt -v ON_ERROR_STOP=1 -c "$2" -c "SELECT ${3:-bench_run}('$1', $md)" >/dev/null
  done
  echo "$db: $1 done $(date +%T)"
}
R="SET ROLE aegis_tenant;"
run truth "SET enable_indexscan=off;"
run v3_superuser "SELECT 1;"

psql "$B" -q -v ON_ERROR_STOP=1 <<'SQL'
ALTER POLICY tenant_isolation ON repos USING (aegis_tenants() IS NULL OR tenant_id = ANY (aegis_tenants()));
ALTER POLICY tenant_isolation ON repo_memories USING (aegis_tenants() IS NULL OR aegis_tenant_repo(repo_id));
ALTER POLICY tenant_isolation ON repo_memory_embeddings USING (aegis_tenants() IS NULL OR repo_id IN (SELECT id FROM repos WHERE tenant_id = ANY (aegis_tenants())));
SQL
run v3_system_old "$R SET app.scope='system';"
run v3_tenants_old "$R SET app.tenant_ids = '$T';"
run v3_tenant_old "$R" bench_run_own

psql "$B" -q -v ON_ERROR_STOP=1 <<'SQL'
ALTER POLICY tenant_isolation ON repos USING ((SELECT aegis_tenants()) IS NULL OR tenant_id = ANY (((SELECT aegis_tenants()))::bigint[]));
ALTER POLICY tenant_isolation ON repo_memories USING ((SELECT aegis_tenants()) IS NULL OR repo_id IN (SELECT id FROM repos WHERE tenant_id = ANY (((SELECT aegis_tenants()))::bigint[])));
ALTER POLICY tenant_isolation ON repo_memory_embeddings USING ((SELECT aegis_tenants()) IS NULL OR repo_id IN (SELECT id FROM repos WHERE tenant_id = ANY (((SELECT aegis_tenants()))::bigint[])));
SQL
run v3_system_new "$R SET app.scope='system';"
run v3_tenants_new "$R SET app.tenant_ids = '$T';"
run v3_tenant_new "$R" bench_run_own
