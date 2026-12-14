-- Analyze the entity table after 2% of its rows change, not the default 10%.
-- The planner depends on how common each kind is, and a kind that is new or
-- still rare is missing from the statistics until the next analyze. At 48
-- million rows the default waits for 4.8 million changes. Analyze reads a fixed
-- sample, so its cost does not grow with the table.
--
-- This changes only the catalog and blocks neither reads nor writes.
ALTER TABLE edda_galaxy.entity SET (autovacuum_analyze_scale_factor = 0.02);
