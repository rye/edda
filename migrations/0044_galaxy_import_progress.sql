CREATE TABLE IF NOT EXISTS edda_galaxy.import_progress (
	root text NOT NULL,
	scope_hash text NOT NULL,
	observed_at timestamptz NOT NULL,
	source text NOT NULL,
	ordinal bigint NOT NULL,
	selected bigint NOT NULL,
	outside bigint NOT NULL,
	deferred bigint NOT NULL,
	complete boolean NOT NULL,
	skipped_future_patches bigint,
	source_position bigint,
	source_total bigint,
	root_free_bytes bigint,
	root_total_bytes bigint,
	database_volume_free_bytes bigint,
	database_volume_total_bytes bigint,
	database_bytes bigint,
	PRIMARY KEY (root, scope_hash, source, observed_at)
);

CREATE TABLE IF NOT EXISTS edda_galaxy.coverage_snapshot (
	id bigserial PRIMARY KEY,
	kind text NOT NULL CHECK (kind IN ('import', 'store')),
	root text,
	scope_hash text,
	source text,
	ordinal bigint,
	observed_at timestamptz NOT NULL,
	complete boolean NOT NULL,
	data jsonb NOT NULL CHECK (octet_length(data::text) <= 4194304)
);
CREATE INDEX IF NOT EXISTS coverage_snapshot_kind_time ON edda_galaxy.coverage_snapshot (kind, observed_at DESC);

-- Private continuation of the category tallies hidden by the top-32 view.
CREATE TABLE IF NOT EXISTS edda_galaxy.coverage_import_categories (
	snapshot_id bigint PRIMARY KEY REFERENCES edda_galaxy.coverage_snapshot(id) ON DELETE CASCADE,
	data jsonb NOT NULL CHECK (octet_length(data::text) <= 4194304)
);

REVOKE ALL ON edda_galaxy.import_progress, edda_galaxy.coverage_snapshot,
	edda_galaxy.coverage_import_categories FROM PUBLIC;
REVOKE ALL ON SEQUENCE edda_galaxy.coverage_snapshot_id_seq FROM PUBLIC;
