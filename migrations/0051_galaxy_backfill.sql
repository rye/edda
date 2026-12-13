CREATE TABLE edda_galaxy.backfill_cursor (
	extractor text NOT NULL,
	shard smallint NOT NULL CHECK (shard BETWEEN 0 AND 15),
	revision integer NOT NULL CHECK (revision > 0),
	last_hash text,
	chunks bigint NOT NULL DEFAULT 0 CHECK (chunks >= 0),
	systems bigint NOT NULL DEFAULT 0 CHECK (systems >= 0),
	complete boolean NOT NULL DEFAULT false,
	PRIMARY KEY (extractor, shard)
);
REVOKE ALL ON edda_galaxy.backfill_cursor FROM PUBLIC;
