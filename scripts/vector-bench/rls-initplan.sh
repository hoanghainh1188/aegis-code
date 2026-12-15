#!/bin/sh
# #829 side finding: the RLS policies of the tables the query reads, with
# aegis_tenants() in a scalar subquery (evaluated once, as an InitPlan)
# instead of per row. Compares system and tenant-held runs before and
# after; puts the migrations' policies back at the end.
set -eu
db=${DB:-m829}
B=postgres://postgres:aegis@127.0.0.1:${PORT:-55432}/$db
T="{$(psql "$B" -qAt -c "SELECT string_agg(id::text, ',') FROM tenants")}"
bench() { psql "$B" -qAt -v ON_ERROR_STOP=1 -c "SET ROLE aegis_tenant; $2 SET hnsw.iterative_scan=relaxed_order;" -c "SELECT bench_run('$1', 0.5)" >/dev/null; echo "$1 done"; }
bench tenant_current "SET app.tenant_ids = '$T';"
psql "$B" -q -v ON_ERROR_STOP=1 <<'SQL'
ALTER POLICY tenant_isolation ON repos USING ((SELECT aegis_tenants()) IS NULL OR tenant_id = ANY (((SELECT aegis_tenants()))::bigint[]));
ALTER POLICY tenant_isolation ON repo_memories USING ((SELECT aegis_tenants()) IS NULL OR aegis_tenant_repo(repo_id));
ALTER POLICY tenant_isolation ON repo_memory_embeddings USING ((SELECT aegis_tenants()) IS NULL OR repo_id IN (SELECT id FROM repos WHERE tenant_id = ANY (((SELECT aegis_tenants()))::bigint[])));
SQL
bench prod_initplan "SET app.scope='system';"
bench tenant_initplan "SET app.tenant_ids = '$T';"
psql "$B" -q -v ON_ERROR_STOP=1 <<'SQL'
ALTER POLICY tenant_isolation ON repos USING (aegis_tenants() IS NULL OR tenant_id = ANY (aegis_tenants()));
ALTER POLICY tenant_isolation ON repo_memories USING (aegis_tenants() IS NULL OR aegis_tenant_repo(repo_id));
ALTER POLICY tenant_isolation ON repo_memory_embeddings USING (aegis_tenants() IS NULL OR repo_id IN (SELECT id FROM repos WHERE tenant_id = ANY (aegis_tenants())));
SQL
