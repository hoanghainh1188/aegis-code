-- Row-Level Security for the tables that know their tenant only through a
-- job (#848). #832 and #847 hold `repos` and the tables with a `repo_id`;
-- these reach their repo one step further: by `job_id`, by the job's
-- `ledger_key`, or by a memory's `repo_memories` row.
--
-- A policy that follows that step (row → job → repo, each table under its
-- own policy) cost 10 to 100 times the query on a tenant's request: the
-- KPI over 10k jobs went from 0.16 s to 2.1 s. So each row carries its
-- job's repo in `repo_id`, filled by a trigger, and the policy reads that
-- one column. A job never changes repo, so moving a repo to another tenant
-- needs no update here.
--
-- The trigger always sets `repo_id` from the row's own job, whatever the
-- insert said: a tenant cannot claim another tenant's repo, and a job it
-- cannot see (its policy) gives NULL, which the policy refuses. A ledger
-- with no job (a CLI run's) has no repo: no tenant's, like an audit row
-- with no repo. With no tenant set, every row stays visible, as before.
--
-- Expand only: an older server ignores the column; the trigger fills it
-- for the rows it writes.

-- Which repo a row belongs to, by its key.
CREATE FUNCTION aegis_repo_of_job() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    NEW.repo_id := (SELECT repo_id FROM jobs WHERE id = NEW.job_id);
    RETURN NEW;
END
$$;

CREATE FUNCTION aegis_repo_of_ledger() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    NEW.repo_id := (SELECT repo_id FROM jobs WHERE ledger_key = NEW.ledger_key);
    RETURN NEW;
END
$$;

CREATE FUNCTION aegis_repo_of_memory() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    NEW.repo_id := (SELECT repo_id FROM repo_memories WHERE id = NEW.memory_id);
    RETURN NEW;
END
$$;

DO $$
DECLARE
    spec text;
    t text;
    key text;
    fill text;
BEGIN
    FOREACH spec IN ARRAY ARRAY[
        -- table:key column:trigger function
        'runs:job_id:aegis_repo_of_job',
        'job_patches:job_id:aegis_repo_of_job',
        'job_approvals:job_id:aegis_repo_of_job',
        'job_diagnoses:job_id:aegis_repo_of_job',
        'job_revisions:job_id:aegis_repo_of_job',
        'job_dependencies:job_id:aegis_repo_of_job',
        'job_recalled_memories:job_id:aegis_repo_of_job',
        'feature_plans:job_id:aegis_repo_of_job',
        'feature_restacks:job_id:aegis_repo_of_job',
        'webhook_deliveries:job_id:aegis_repo_of_job',
        'ledger_events:ledger_key:aegis_repo_of_ledger',
        'job_checkpoints:ledger_key:aegis_repo_of_ledger',
        'issue_records:ledger_key:aegis_repo_of_ledger',
        'repo_memory_embeddings:memory_id:aegis_repo_of_memory'
    ] LOOP
        t := split_part(spec, ':', 1);
        key := split_part(spec, ':', 2);
        fill := split_part(spec, ':', 3);

        -- A copy of the job's repo, kept by the trigger: no foreign key, so
        -- the large ledger tables need no validation scan.
        EXECUTE format('ALTER TABLE %I ADD COLUMN repo_id bigint', t);
        EXECUTE format(
            'CREATE TRIGGER aegis_repo BEFORE INSERT OR UPDATE OF %I ON %I '
            'FOR EACH ROW EXECUTE FUNCTION %I()',
            key, t, fill
        );

        EXECUTE format('ALTER TABLE %I ENABLE ROW LEVEL SECURITY', t);
        EXECUTE format('ALTER TABLE %I FORCE ROW LEVEL SECURITY', t);
        -- `IN (…)`, not a per-row EXISTS: Postgres hashes the tenants' few
        -- repos once per query.
        EXECUTE format(
            'CREATE POLICY tenant_isolation ON %I USING (aegis_tenants() IS NULL OR repo_id IN '
            '(SELECT id FROM repos WHERE tenant_id = ANY (aegis_tenants())))',
            t
        );
    END LOOP;
END
$$;

-- The rows written before: no tenant is set here, so every job is seen.
UPDATE runs x SET repo_id = j.repo_id FROM jobs j WHERE j.id = x.job_id;
UPDATE job_patches x SET repo_id = j.repo_id FROM jobs j WHERE j.id = x.job_id;
UPDATE job_approvals x SET repo_id = j.repo_id FROM jobs j WHERE j.id = x.job_id;
UPDATE job_diagnoses x SET repo_id = j.repo_id FROM jobs j WHERE j.id = x.job_id;
UPDATE job_revisions x SET repo_id = j.repo_id FROM jobs j WHERE j.id = x.job_id;
UPDATE job_dependencies x SET repo_id = j.repo_id FROM jobs j WHERE j.id = x.job_id;
UPDATE job_recalled_memories x SET repo_id = j.repo_id FROM jobs j WHERE j.id = x.job_id;
UPDATE feature_plans x SET repo_id = j.repo_id FROM jobs j WHERE j.id = x.job_id;
UPDATE feature_restacks x SET repo_id = j.repo_id FROM jobs j WHERE j.id = x.job_id;
UPDATE webhook_deliveries x SET repo_id = j.repo_id FROM jobs j WHERE j.id = x.job_id;
UPDATE ledger_events x SET repo_id = j.repo_id FROM jobs j WHERE j.ledger_key = x.ledger_key;
UPDATE job_checkpoints x SET repo_id = j.repo_id FROM jobs j WHERE j.ledger_key = x.ledger_key;
UPDATE issue_records x SET repo_id = j.repo_id FROM jobs j WHERE j.ledger_key = x.ledger_key;
UPDATE repo_memory_embeddings x SET repo_id = m.repo_id FROM repo_memories m
    WHERE m.id = x.memory_id;
