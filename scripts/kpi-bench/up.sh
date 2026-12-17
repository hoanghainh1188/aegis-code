#!/bin/sh
# #877: a PostgreSQL with the aegis schema and a synthetic history for
# kpi_records (seed.sql), then bench.sh.
# Usage: [TENANTS=20] [JOBS=60000] [DB=k877] [PORT=55877] scripts/kpi-bench/up.sh
set -eu
db=${DB:-k877}
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
port=${PORT:-55877}
B=postgres://postgres:aegis@127.0.0.1:$port

docker inspect aegis-kpi-bench >/dev/null 2>&1 ||
    docker run -d --rm --name aegis-kpi-bench -e POSTGRES_PASSWORD=aegis \
        -p "127.0.0.1:$port:5432" --shm-size=1g postgres:17-alpine \
        -c shared_buffers=512MB -c work_mem=16MB >/dev/null
until psql "$B/postgres" -qAtc 'SELECT 1' >/dev/null 2>&1; do sleep 1; done

psql "$B/postgres" -qc "DROP DATABASE IF EXISTS $db" -qc "CREATE DATABASE $db"
sqlx migrate run --source "$root/crates/aegis-store/migrations" --database-url "$B/$db" >/dev/null
psql "$B/$db" -v ON_ERROR_STOP=1 -v tenants="${TENANTS:-20}" -v jobs="${JOBS:-60000}" -1 -qf "$here/seed.sql"
