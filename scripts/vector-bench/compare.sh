#!/bin/sh
# #854: the query before (v1, the planner's choice) and after (v2, the
# repo's candidates first) against brute force, as the server runs them
# (role aegis_tenant, app.scope = 'system'): with the HNSW indexes older
# versions made, then without them, as migration 20261218090000 leaves
# the table. Usage: [DB=m829] scripts/vector-bench/compare.sh
set -eu
db=${DB:-m829}
B=postgres://postgres:aegis@127.0.0.1:${PORT:-55432}/$db
RLS="SET ROLE aegis_tenant; SET app.scope='system'; SET hnsw.iterative_scan=relaxed_order;"
run() {
  for md in 2.0 0.5; do
    psql "$B" -qAt -v ON_ERROR_STOP=1 -c "$2" -c "SELECT bench_run('$1', $md)" \
        -c "SELECT bench_mark('$1')" >/dev/null
  done
  echo "$db: $1 done $(date +%T)"
}
run truth       "SET enable_indexscan=off;"
run v1_index    "$RLS"
run v2_index    "$RLS"
psql "$B" -qc "DROP INDEX IF EXISTS repo_memory_embeddings_hnsw_768, repo_memory_embeddings_hnsw_1536"
run v1_noindex  "$RLS"
run v2_noindex  "$RLS"
