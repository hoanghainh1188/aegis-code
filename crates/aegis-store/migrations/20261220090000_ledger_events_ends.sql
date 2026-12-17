-- #877: where a ledger ended, for kpi_records to ask each ledger in scope
-- whether its saved record is older than its end, by index alone. One row
-- per `finished` and `reviewed`: a few per ledger.
CREATE INDEX ledger_events_ends ON ledger_events (ledger_key, recorded_at)
    WHERE kind IN ('finished', 'reviewed');
