-- A generated name is not stored. One that a region gave spells the region, so
-- this finds the systems whose names can start with a text. The names of sectors
-- need no index, because a sector is a cube on the map. Few systems have a
-- region. Building this reads the whole table, so it must not lock out writers.
CREATE INDEX CONCURRENTLY IF NOT EXISTS system_region ON galaxy.system (region, address)
	WHERE region IS NOT NULL;
