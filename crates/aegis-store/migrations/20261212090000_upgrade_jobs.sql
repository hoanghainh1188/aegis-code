-- Upgrade jobs started from the server (#809): jobs of source `upgrade`,
-- queued when a maintainer approves a major End-of-Life proposal for a
-- repo with an approved upgrade recipe. Their target is in `issue_ref` as
-- `upgrade:<recipe> <product> <cycle> <version>`. Expand only (#176).

ALTER TABLE jobs DROP CONSTRAINT jobs_source_check;
ALTER TABLE jobs ADD CONSTRAINT jobs_source_check
    CHECK (source IN (
        'cli', 'github', 'gitlab', 'jira', 'backlog', 'jsm', 'servicenow',
        'sonar', 'ci', 'review', 'cve', 'apm', 'deprecation', 'restack',
        'upgrade'
    ));
