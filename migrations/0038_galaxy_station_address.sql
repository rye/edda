-- Run outside a transaction using edda_galaxy::migrate_online.
-- Narrow stable system identity only; retain the query's exact partial predicate.
CREATE INDEX CONCURRENTLY galaxy_station_address ON edda_galaxy.entity
((data->'position'->>'systemAddress'))
WHERE world='live' AND kind='station';
