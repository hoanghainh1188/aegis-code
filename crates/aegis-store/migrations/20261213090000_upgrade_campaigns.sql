-- Cross-repo upgrade campaigns (#757, ADR 0020 Decision 3): a library's
-- release rolled out to the repos that use it. The library's PR comes first
-- (an `upgrade` job of the library repo, or one people make); once a person
-- has merged and published it, one `upgrade` job per consumer repo is
-- queued, under the campaign's budget ceiling. aegis never merges or
-- publishes. Expand only (#176).

CREATE TABLE upgrade_campaigns (
    id BIGSERIAL PRIMARY KEY,
    name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 100),
    library_repo_id BIGINT NOT NULL REFERENCES repos (id) ON DELETE CASCADE,
    -- The recipe of the library repo's own job; NULL when people make the
    -- library's PR.
    library_recipe TEXT,
    library_job_id BIGINT REFERENCES jobs (id) ON DELETE SET NULL,
    -- What is upgraded: the library, from and to which release.
    library TEXT NOT NULL,
    from_version TEXT NOT NULL,
    to_version TEXT NOT NULL,
    -- The recipe each consumer's job runs.
    recipe TEXT NOT NULL,
    budget_usd DOUBLE PRECISION NOT NULL CHECK (budget_usd > 0),
    state TEXT NOT NULL DEFAULT 'library'
        CHECK (state IN ('library', 'library_merged', 'fanned_out')),
    created_by TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    library_merged_at TIMESTAMPTZ,
    -- Who said the library is merged and published, and when.
    published_by TEXT,
    published_at TIMESTAMPTZ
);

CREATE TABLE upgrade_campaign_consumers (
    campaign_id BIGINT NOT NULL REFERENCES upgrade_campaigns (id) ON DELETE CASCADE,
    repo_id BIGINT NOT NULL REFERENCES repos (id) ON DELETE CASCADE,
    position INT NOT NULL CHECK (position >= 0),
    job_id BIGINT REFERENCES jobs (id) ON DELETE SET NULL,
    PRIMARY KEY (campaign_id, repo_id)
);

CREATE INDEX upgrade_campaigns_library_job ON upgrade_campaigns (library_job_id);
CREATE INDEX upgrade_campaign_consumers_job ON upgrade_campaign_consumers (job_id);
