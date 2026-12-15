DROP TABLE IF EXISTS bench_result;
CREATE TABLE bench_result (
    config text, space text, qid int, md float8, ms float8, ids bigint[], hnsw bool,
    PRIMARY KEY (config, qid, md)
);
GRANT SELECT, INSERT, DELETE ON bench_result TO aegis_tenant;

-- The vector.rs query, LIMIT 50 as VECTOR_DEPTH; md = 1 - min_similarity.
CREATE OR REPLACE FUNCTION bench_sql(dims int) RETURNS text LANGUAGE sql IMMUTABLE AS $f$
SELECT format($q$
WITH tenant_repos AS (
    SELECT r.id FROM repos r JOIN repos me ON me.tenant_id = r.tenant_id WHERE me.id = $1)
SELECT array_agg(id ORDER BY rank) FROM (
SELECT id, row_number() OVER (ORDER BY distance, id DESC) AS rank FROM (
    SELECT e.memory_id AS id,
           (e.embedding::vector(%1$s)) <=> ($2::real[]::vector(%1$s)) AS distance
      FROM repo_memory_embeddings e JOIN repo_memories m ON m.id = e.memory_id
     WHERE e.dimensions = %1$s AND e.model = $3 AND m.obsolete_at IS NULL
       AND (m.repo_id = $1 OR (m.scope = 'tenant'
            AND m.repo_id IN (SELECT id FROM tenant_repos)))
     ORDER BY distance LIMIT 50) AS near
 WHERE distance <= $4) AS ranked$q$, dims)
$f$;

-- #854: the candidates first, then exact distances behind OFFSET 0.
CREATE OR REPLACE FUNCTION bench_sql_v2(dims int) RETURNS text LANGUAGE sql IMMUTABLE AS $f$
SELECT format($q$
WITH candidates AS MATERIALIZED (
    SELECT m.id FROM repo_memories m
     WHERE m.obsolete_at IS NULL
       AND (m.repo_id = $1 OR (m.scope = 'tenant' AND m.repo_id IN (
            SELECT r.id FROM repos r JOIN repos me ON me.tenant_id = r.tenant_id WHERE me.id = $1))))
SELECT array_agg(id ORDER BY rank) FROM (
SELECT id, row_number() OVER (ORDER BY distance, id DESC) AS rank FROM (
    SELECT id, distance FROM (
        SELECT e.memory_id AS id,
               (e.embedding::vector(%1$s)) <=> ($2::real[]::vector(%1$s)) AS distance
          FROM candidates c JOIN repo_memory_embeddings e ON e.memory_id = c.id
         WHERE e.dimensions = %1$s AND e.model = $3
        OFFSET 0) AS scored
     ORDER BY distance LIMIT 50) AS near
 WHERE distance <= $4) AS ranked$q$, dims)
$f$;

-- #854, as shipped: each part of the candidates by its repo's index, and
-- each candidate's embedding by its primary key (LATERAL ... OFFSET 0).
CREATE OR REPLACE FUNCTION bench_sql_v3(dims int) RETURNS text LANGUAGE sql IMMUTABLE AS $f$
SELECT format($q$
WITH candidates AS (
    SELECT m.id FROM repo_memories m
     WHERE m.repo_id = $1 AND m.obsolete_at IS NULL
    UNION
    SELECT m.id FROM repos me
      JOIN repos r ON r.tenant_id = me.tenant_id
      JOIN repo_memories m ON m.repo_id = r.id AND m.scope = 'tenant'
     WHERE me.id = $1 AND m.obsolete_at IS NULL)
SELECT array_agg(id ORDER BY rank) FROM (
SELECT id, row_number() OVER (ORDER BY distance, id DESC) AS rank FROM (
    SELECT id, distance FROM (
        SELECT c.id, (e.embedding::vector(%1$s)) <=> ($2::real[]::vector(%1$s)) AS distance
          FROM candidates c
          CROSS JOIN LATERAL (
              SELECT embedding FROM repo_memory_embeddings
               WHERE memory_id = c.id AND dimensions = %1$s AND model = $3
              OFFSET 0) AS e
        OFFSET 0) AS scored
     ORDER BY distance LIMIT 50) AS near
 WHERE distance <= $4) AS ranked$q$, dims)
$f$;

-- The query a config runs: v2 or v3 (#854) for configs named so, else v1.
CREATE OR REPLACE FUNCTION bench_query_sql(config text, dims int) RETURNS text LANGUAGE sql IMMUTABLE AS $f$
SELECT CASE WHEN config LIKE 'v2%' THEN bench_sql_v2(dims)
            WHEN config LIKE 'v3%' THEN bench_sql_v3(dims) ELSE bench_sql(dims) END
$f$;

CREATE OR REPLACE FUNCTION bench_run(config text, md float8)
RETURNS void LANGUAGE plpgsql AS $$
DECLARE q record; s record; t0 timestamptz; ms float8; got bigint[]; plan text;
BEGIN
    DELETE FROM bench_result r WHERE r.config = bench_run.config AND r.md = bench_run.md;
    FOR q IN SELECT * FROM bench_query ORDER BY id LOOP
        SELECT * INTO s FROM bench_space WHERE name = q.space;
        FOR i IN 1..2 LOOP  -- round 1 warms the cache; round 2 is timed
            t0 := clock_timestamp();
            EXECUTE bench_query_sql(config, s.dims) INTO got USING q.repo_id, q.vec, s.model, md;
            ms := extract(epoch FROM clock_timestamp() - t0) * 1000;
        END LOOP;
        INSERT INTO bench_result VALUES (config, q.space, q.id, md, ms, coalesce(got, '{}'), NULL);
    END LOOP;
END $$;
-- Whether a plan uses the HNSW index: EXPLAIN returns one row per line,
-- so look at all of them.
CREATE OR REPLACE FUNCTION bench_uses_hnsw(config text, qid int, md float8) RETURNS bool LANGUAGE plpgsql AS $$
DECLARE q record; s record; line text;
BEGIN
    SELECT * INTO q FROM bench_query WHERE id = qid; SELECT * INTO s FROM bench_space WHERE name = q.space;
    FOR line IN EXECUTE 'EXPLAIN ' || bench_query_sql(config, s.dims) USING q.repo_id, q.vec, s.model, md LOOP
        IF line LIKE '%hnsw%' THEN RETURN true; END IF;
    END LOOP;
    RETURN false;
END $$;
CREATE OR REPLACE FUNCTION bench_mark(config text) RETURNS void LANGUAGE sql AS $$
    UPDATE bench_result r SET hnsw = bench_uses_hnsw(r.config, r.qid, r.md) WHERE r.config = bench_mark.config
$$;
GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA public TO aegis_tenant;
