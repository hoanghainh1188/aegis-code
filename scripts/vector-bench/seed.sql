-- #829 synthetic data: :tenants tenants x 5 repos, :per_repo memories per
-- repo (defaults 20 and 1000: 100k). Space A: 768 dims (the first 60 % of
-- the repos); space B: 1536 dims (the rest).
\if :{?tenants}
\else
\set tenants 20
\endif
\if :{?per_repo}
\else
\set per_repo 1000
\endif
-- Each memory belongs to one of 500 global
-- topics per space: vector = topic centroid + noise, so same-topic
-- vectors are ~0.73 cosine-alike and the nearest neighbours of a query
-- are spread across every repo (the hard case for a filtered HNSW scan).

SELECT setseed(0.829);

INSERT INTO tenants (slug, name)
SELECT 'tenant-' || t, 'Tenant ' || t FROM generate_series(2, :tenants) t;

INSERT INTO repos (slug, url, default_branch, language, mode, tenant_id)
SELECT 'repo-' || r, 'https://example.test/repo-' || r, 'main', 'rust', 'poc',
       (SELECT id FROM tenants ORDER BY id OFFSET ((r - 1) / 5) LIMIT 1)
  FROM generate_series(1, :tenants * 5) r;

CREATE TABLE bench_space (name text PRIMARY KEY, model text, dims int, first_repo int, last_repo int);
INSERT INTO bench_space VALUES
    ('A', 'bench-embed-768', 768, 1, :tenants * 3),
    ('B', 'bench-embed-1536', 1536, :tenants * 3 + 1, :tenants * 5);

CREATE TABLE bench_centroid (space text, topic int, v real[], PRIMARY KEY (space, topic));
INSERT INTO bench_centroid
SELECT s.name, t, ARRAY(SELECT (random() - 0.5)::real FROM generate_series(1, s.dims) WHERE t > 0)
  FROM bench_space s, generate_series(1, 500) t;

CREATE TABLE bench_memory (memory_id bigint PRIMARY KEY, space text, topic int);

WITH r AS (
    SELECT r.id AS repo_id, row_number() OVER (ORDER BY r.id) AS n
      FROM repos r WHERE r.slug LIKE 'repo-%'
), m AS (
    INSERT INTO repo_memories (repo_id, kind, source_ref, title, summary, scope, obsolete_at)
    SELECT r.repo_id, 'merged_pr', 'pr-' || i, 'memory ' || i, 'synthetic memory for #829',
           CASE WHEN random() < 0.1 THEN 'tenant' ELSE 'repo' END,
           CASE WHEN random() < 0.02 THEN now() END
      FROM r, generate_series(1, :per_repo) i
    RETURNING id, repo_id
)
INSERT INTO bench_memory
SELECT m.id, s.name, 1 + floor(random() * 500)::int
  FROM m JOIN r USING (repo_id)
  JOIN bench_space s ON r.n BETWEEN s.first_repo AND s.last_repo;

INSERT INTO repo_memory_embeddings (memory_id, model, dimensions, embedding)
SELECT b.memory_id, s.model, s.dims,
       ARRAY(SELECT (c.v[i] + 0.6 * (random() - 0.5))::real
               FROM generate_series(1, s.dims) i WHERE b.memory_id > 0)
  FROM bench_memory b
  JOIN bench_space s ON s.name = b.space
  JOIN bench_centroid c ON c.space = b.space AND c.topic = b.topic;

-- 200 queries per space: a new memory on the topic of one in the repo.
CREATE TABLE bench_query (id int PRIMARY KEY, space text, repo_id bigint, vec real[]);
INSERT INTO bench_query
SELECT row_number() OVER (), q.space, q.repo_id,
       ARRAY(SELECT (c.v[i] + 0.6 * (random() - 0.5))::real
               FROM generate_series(1, s.dims) i WHERE q.memory_id > 0)
  FROM (
      SELECT * FROM (
          SELECT b.space, b.memory_id, b.topic, m.repo_id,
                 row_number() OVER (PARTITION BY b.space ORDER BY random()) AS k
            FROM bench_memory b JOIN repo_memories m ON m.id = b.memory_id
           WHERE m.obsolete_at IS NULL
      ) picked WHERE k <= 200
  ) q
  JOIN bench_space s ON s.name = q.space
  JOIN bench_centroid c ON c.space = q.space AND c.topic = q.topic;

ANALYZE;
SELECT space, count(*) FROM bench_query GROUP BY 1;
SELECT dimensions, count(*) FROM repo_memory_embeddings GROUP BY 1;
