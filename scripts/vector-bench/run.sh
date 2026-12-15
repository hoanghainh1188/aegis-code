#!/bin/sh
# #829: runs the vector.rs query (LIMIT 50) for the 400 bench queries under
# each configuration, as the server does (role aegis_tenant, app.scope =
# 'system') unless named otherwise. "truth" is brute force: no index scan.
# FORCE turns off every other plan so the HNSW index is used, as the
# planner might choose at another scale. Takes ~30 minutes.
set -eu
db=${DB:-m829}
B=postgres://postgres:aegis@127.0.0.1:${PORT:-55432}/$db
FORCE="SET enable_hashjoin=off; SET enable_mergejoin=off; SET enable_bitmapscan=off; SET enable_seqscan=off; SET enable_sort=off;"
RLS="SET ROLE aegis_tenant; SET app.scope='system';"
run() {
  for md in 2.0 0.5; do  # 2.0: the top 50 as they are; 0.5: min_similarity 0.5
    psql "$B" -qAt -v ON_ERROR_STOP=1 -c "$2" -c "SELECT bench_run('$1', $md)" \
        -c "SELECT bench_mark('$1')" >/dev/null
  done
  echo "$1 done $(date +%T)"
}
run truth          "SET enable_indexscan=off;"
run prod_relaxed   "$RLS SET hnsw.iterative_scan=relaxed_order;"
run prod_off       "$RLS SET hnsw.iterative_scan=off;"
run prod_superuser "SET hnsw.iterative_scan=relaxed_order;"
run hnsw_off       "$RLS $FORCE SET hnsw.iterative_scan=off;"
run hnsw_off_ef200 "$RLS $FORCE SET hnsw.iterative_scan=off; SET hnsw.ef_search=200;"
run hnsw_relaxed   "$RLS $FORCE SET hnsw.iterative_scan=relaxed_order;"
run hnsw_strict    "$RLS $FORCE SET hnsw.iterative_scan=strict_order;"
# Without the indexes, then put them back.
psql "$B" -qc "DROP INDEX repo_memory_embeddings_hnsw_768, repo_memory_embeddings_hnsw_1536"
run noindex        "$RLS SET hnsw.iterative_scan=relaxed_order;"
psql "$B" -q <<'SQL'
CREATE INDEX repo_memory_embeddings_hnsw_768 ON repo_memory_embeddings
    USING hnsw ((embedding::vector(768)) vector_cosine_ops) WHERE dimensions = 768;
CREATE INDEX repo_memory_embeddings_hnsw_1536 ON repo_memory_embeddings
    USING hnsw ((embedding::vector(1536)) vector_cosine_ops) WHERE dimensions = 1536;
SQL
