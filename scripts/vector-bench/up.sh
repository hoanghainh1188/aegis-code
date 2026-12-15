#!/bin/sh
# #829: a pgvector PostgreSQL with the aegis schema, 100k synthetic memory
# embeddings and the HNSW indexes the server creates (memory/vector.rs).
# Usage: [TENANTS=20] [PER_REPO=1000] [DB=m829] scripts/vector-bench/up.sh
# (then run.sh, then report.sql). TENANTS=200 seeds 1M vectors.
set -eu
db=${DB:-m829}
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
port=${PORT:-55432}
B=postgres://postgres:aegis@127.0.0.1:$port

docker inspect aegis-vector-bench >/dev/null 2>&1 ||
    docker run -d --rm --name aegis-vector-bench -e POSTGRES_PASSWORD=aegis \
        -p "127.0.0.1:$port:5432" --shm-size=4g pgvector/pgvector:pg17 \
        -c shared_buffers=1GB -c maintenance_work_mem=1GB -c work_mem=64MB \
        -c max_parallel_maintenance_workers=4 >/dev/null
until psql "$B/postgres" -qAtc 'SELECT 1' >/dev/null 2>&1; do sleep 1; done

psql "$B/postgres" -qc "CREATE DATABASE $db"
sqlx migrate run --source "$root/crates/aegis-store/migrations" --database-url "$B/$db"
psql "$B/$db" -v ON_ERROR_STOP=1 -v tenants="${TENANTS:-20}" -v per_repo="${PER_REPO:-1000}" -qf "$here/seed.sql"
psql "$B/$db" -v ON_ERROR_STOP=1 -q <<'SQL'
CREATE EXTENSION IF NOT EXISTS vector;
CREATE INDEX repo_memory_embeddings_hnsw_768 ON repo_memory_embeddings
    USING hnsw ((embedding::vector(768)) vector_cosine_ops) WHERE dimensions = 768;
CREATE INDEX repo_memory_embeddings_hnsw_1536 ON repo_memory_embeddings
    USING hnsw ((embedding::vector(1536)) vector_cosine_ops) WHERE dimensions = 1536;
ANALYZE;
SQL
psql "$B/$db" -v ON_ERROR_STOP=1 -qf "$here/bench.sql"
echo "ready: $B/$db"
