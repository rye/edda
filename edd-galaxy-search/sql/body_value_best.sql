-- Optional. Lets a search for the most valuable bodies in a wide radius start with
-- the highest values of the galaxy instead of reading the map cell by cell. It has
-- everything that is read of a body until it is clear that it is near enough. No
-- migration creates it, and without it such a search walks outward as before. Run
-- this outside a transaction. It doesn't lock out writers.
CREATE INDEX CONCURRENTLY IF NOT EXISTS body_value_best ON galaxy.body_value (value_cr)
	INCLUDE (system_address, body_id, x, y, z);
