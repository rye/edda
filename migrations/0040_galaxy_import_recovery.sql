-- Lead-owned registration of the additive source-run recovery contract.
-- Additive source-run recovery extension. Canonical authority is untouched.
-- Take the global import session exclusion before applying this migration.
ALTER TABLE edda_galaxy_v1.import_seen
	ADD COLUMN index_committed boolean NOT NULL DEFAULT false,
	ADD COLUMN details_committed boolean NOT NULL DEFAULT false,
	ADD CONSTRAINT import_seen_detail_requires_index CHECK (
		NOT details_committed OR (index_committed AND first_selected_ordinal IS NOT NULL)
	);
-- Staging from the old, unused counter protocol cannot be resumed as new state.
TRUNCATE edda_galaxy_v1.import_seen, edda_galaxy_v1.import_seen_lease;
CREATE TABLE edda_galaxy_v1.import_deferred (
	binding_hash bytea NOT NULL REFERENCES edda_galaxy_v1.import_run,
	ordinal bigint NOT NULL CHECK(ordinal>0),
	address edda_galaxy_v1.game_id,
	raw_record_sha256 bytea NOT NULL CHECK(octet_length(raw_record_sha256)=32),
	index_reason text CHECK(index_reason IN ('directory_rejected','unlocated')),
	detail_reason text CHECK(detail_reason IN ('detail_rejected','index_dependency')),
	PRIMARY KEY(binding_hash,ordinal),
	CHECK(index_reason IS NOT NULL OR detail_reason IS NOT NULL),
	CHECK(index_reason IS NOT NULL OR address IS NOT NULL),
	CHECK(detail_reason IS DISTINCT FROM 'index_dependency' OR index_reason IS NOT NULL),
	CHECK(detail_reason IS DISTINCT FROM 'detail_rejected' OR index_reason IS NULL)
);
