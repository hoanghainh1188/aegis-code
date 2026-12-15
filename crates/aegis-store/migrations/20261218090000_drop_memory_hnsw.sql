-- The nearest-memory search is exact over the memories a repo may recall
-- (#854): the HNSW indexes earlier versions made at runtime, one per
-- number of dimensions (`repo_memory_embeddings_hnsw_<d>`), are no longer
-- searched. They take room (547 MB for 100k vectors) and slow every
-- embedding written. A database without pgvector has none.
DO $$
DECLARE
    idx text;
BEGIN
    FOR idx IN
        SELECT c.relname
          FROM pg_class c
          JOIN pg_index i ON i.indexrelid = c.oid
         WHERE i.indrelid = 'repo_memory_embeddings'::regclass
           AND c.relname ~ '^repo_memory_embeddings_hnsw_[0-9]+$'
    LOOP
        EXECUTE format('DROP INDEX %I', idx);
    END LOOP;
END
$$;
