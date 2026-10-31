-- Owner: edda-ingestion. Private operator scan state, never public provenance.
CREATE TABLE edda_ingestion.broad_scan_run (
 id UUID PRIMARY KEY,
 artifact_sha256 TEXT NOT NULL CHECK(artifact_sha256~'^[a-f0-9]{64}$'),
 normalizer_revision INTEGER NOT NULL CHECK(normalizer_revision BETWEEN 1 AND 65535),
 frozen_plan JSONB NOT NULL CHECK(jsonb_typeof(frozen_plan)='object' AND pg_column_size(frozen_plan)<=524288),
 plan_sha256 TEXT NOT NULL CHECK(plan_sha256~'^[a-f0-9]{64}$'),
 execution_token UUID NOT NULL,
 fence BIGINT NOT NULL CHECK(fence>0),
 state TEXT NOT NULL CHECK(state IN ('running','failed','complete')),
 reason TEXT NOT NULL CHECK(reason~'^[a-z0-9_]{1,64}$'),
 committed_records BIGINT NOT NULL DEFAULT 0 CHECK(committed_records BETWEEN 0 AND 262144),
 committed_chunks BIGINT NOT NULL DEFAULT 0 CHECK(committed_chunks BETWEEN 0 AND 262144),
 prefix_sha256 TEXT NOT NULL CHECK(prefix_sha256~'^[a-f0-9]{64}$'),
 admitted_systems BIGINT NOT NULL DEFAULT 0 CHECK(admitted_systems BETWEEN 0 AND 262144),
 admitted_bodies BIGINT NOT NULL DEFAULT 0 CHECK(admitted_bodies BETWEEN 0 AND 1000000),
 admitted_bytes BIGINT NOT NULL DEFAULT 0 CHECK(admitted_bytes BETWEEN 0 AND 67108864),
 deferred_systems BIGINT NOT NULL DEFAULT 0 CHECK(deferred_systems BETWEEN 0 AND 262144),
 identity_records BIGINT NOT NULL DEFAULT 0 CHECK(identity_records BETWEEN 0 AND 262144),
 verified_eof BOOLEAN NOT NULL DEFAULT false,
 source_bytes BIGINT CHECK(source_bytes BETWEEN 0 AND 1073741824),
 created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
 updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
 CHECK(state<>'complete' OR verified_eof),
 CHECK(NOT verified_eof OR state='complete'),
 CHECK(identity_records=committed_records),
 CHECK(admitted_systems+deferred_systems<=committed_records)
);
REVOKE ALL ON edda_ingestion.broad_scan_run FROM PUBLIC;
