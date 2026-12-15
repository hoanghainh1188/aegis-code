-- Per config and space: latency, recall against brute force, and how
-- often the planner used the HNSW index.
WITH truth AS (SELECT qid, md, ids FROM bench_result WHERE config = 'truth'),
r AS (
    SELECT b.config, b.space, b.md, b.ms, b.hnsw,
           CASE WHEN cardinality(t.ids) = 0 THEN 1.0
                ELSE (SELECT count(*) FROM unnest(b.ids) x WHERE x = ANY (t.ids))::float8
                     / cardinality(t.ids) END AS recall,
           cardinality(b.ids) AS got, cardinality(t.ids) AS want
      FROM bench_result b JOIN truth t USING (qid, md)
)
SELECT CASE md WHEN 2.0 THEN 'top-50' ELSE 'output (sim>=0.5)' END AS measure,
       config, space,
       round(percentile_cont(0.5) WITHIN GROUP (ORDER BY ms)::numeric, 1) AS p50_ms,
       round(percentile_cont(0.95) WITHIN GROUP (ORDER BY ms)::numeric, 1) AS p95_ms,
       round(avg(recall)::numeric, 3) AS recall,
       count(*) FILTER (WHERE recall < 1) AS short,
       round(avg(got)::numeric, 1) AS rows, round(avg(want)::numeric, 1) AS exact_rows,
       count(*) FILTER (WHERE hnsw) AS hnsw_plans
  FROM r GROUP BY md, config, space
 ORDER BY md DESC, space,
       array_position(ARRAY['truth','prod_superuser','prod_relaxed','prod_initplan','prod_off','hnsw_off',
                            'hnsw_off_ef200','hnsw_relaxed','hnsw_strict','noindex','tenant_current','tenant_initplan','v1_index','v2_index','v1_noindex','v2_noindex','v3_index','v3_noindex','v3_superuser','v3_system_old','v3_system_new','v3_tenants_old','v3_tenants_new','v3_tenant_old','v3_tenant_new'], config);
