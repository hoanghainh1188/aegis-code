#!/bin/sh
# #877: times kpi_records' query (old.sql or new.sql) for the dashboard of
# the whole fleet, the dashboard of one tenant's 10 repos, and the same
# two from 60 days back, as a pilot report reads them; the median
# "Execution Time" of 5 EXPLAIN ANALYZE runs after a warm-up, with custom
# and generic plans.
# Usage: scripts/kpi-bench/bench.sh old.sql|new.sql   (PORT=55877 DB=k877)
# Without a scope kpi_records still runs old.sql's query: its "fleet" row
# is the same with both.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
B=postgres://postgres:aegis@127.0.0.1:${PORT:-55877}/${DB:-k877}
ten=$(psql "$B" -Atc "SELECT array_agg(id ORDER BY id)::text FROM (SELECT id FROM repos WHERE slug LIKE 'repo-%' ORDER BY id LIMIT 10) r")
one=$(psql "$B" -Atc "SELECT '{' || min(id) || '}' FROM repos WHERE slug LIKE 'repo-%'")
ago="now() - interval '60 days'"
run() { # mode name within since
    rows=$(psql "$B" -qAt -c "SET plan_cache_mode = $1" -f "$here/$file" -c "CREATE TEMP TABLE c AS EXECUTE kpi($3, $4)" -c "SELECT count(*) FROM c" | tail -1)
    ms=$(psql "$B" -qAt <<SQL | grep 'Execution Time' | sed 's/.*: \([0-9.]*\) ms/\1/' | sort -n | sed -n 3p
SET plan_cache_mode = $1;
\i $here/$file
EXECUTE kpi($3, $4);
EXPLAIN (ANALYZE, TIMING OFF) EXECUTE kpi($3, $4);
EXPLAIN (ANALYZE, TIMING OFF) EXECUTE kpi($3, $4);
EXPLAIN (ANALYZE, TIMING OFF) EXECUTE kpi($3, $4);
EXPLAIN (ANALYZE, TIMING OFF) EXECUTE kpi($3, $4);
EXPLAIN (ANALYZE, TIMING OFF) EXECUTE kpi($3, $4);
SQL
)
    printf '%-8s %-20s %-10s rows=%-6s %s ms\n' "$file" "$1" "$2" "$rows" "$ms"
}
file=$1
for mode in force_custom_plan force_generic_plan; do
    run $mode fleet NULL NULL
    run $mode tenant "'$ten'" NULL
    run $mode fleet-60d NULL "$ago"
    run $mode repo-60d "'$one'" "$ago"
done
