-- Stacked feature PRs kept on the part below them (#702): jobs of source
-- `restack`, each moving the parts above `below_job_id` of the feature
-- `parent_job_id` planned, after `below_job_id`'s branch changed or, with
-- `merged_head`, its PR was merged from that commit. A feature's restacks
-- run one at a time. Expand only (#176).

ALTER TABLE jobs DROP CONSTRAINT jobs_source_check;
ALTER TABLE jobs ADD CONSTRAINT jobs_source_check
    CHECK (source IN (
        'cli', 'github', 'gitlab', 'jira', 'backlog', 'jsm', 'servicenow',
        'sonar', 'ci', 'review', 'cve', 'apm', 'deprecation', 'restack'
    ));

CREATE TABLE feature_restacks (
    job_id BIGINT PRIMARY KEY REFERENCES jobs (id) ON DELETE CASCADE,
    parent_job_id BIGINT NOT NULL REFERENCES jobs (id) ON DELETE CASCADE,
    below_job_id BIGINT NOT NULL REFERENCES jobs (id) ON DELETE CASCADE,
    merged_head TEXT CHECK (merged_head ~ '^([0-9a-f]{40}|[0-9a-f]{64})$')
);

CREATE INDEX feature_restacks_parent ON feature_restacks (parent_job_id);
