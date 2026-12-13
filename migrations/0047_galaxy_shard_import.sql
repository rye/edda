CREATE TABLE edda_galaxy.shard_import (
	manifest text NOT NULL,
	scope_hash text NOT NULL,
	shard integer NOT NULL CHECK (shard > 0),
	progress jsonb NOT NULL,
	failed boolean NOT NULL DEFAULT false,
	PRIMARY KEY (manifest, scope_hash, shard)
);
