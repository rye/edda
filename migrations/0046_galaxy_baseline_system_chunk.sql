-- Run outside a transaction using edda_galaxy::migrate_online.
-- Index the referencing column for baseline chunk deletion checks.
CREATE INDEX CONCURRENTLY galaxy_baseline_system_chunk ON edda_galaxy.baseline_system(chunk);
