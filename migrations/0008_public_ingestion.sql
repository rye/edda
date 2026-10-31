-- Owner: edda-ingestion. Operational metadata is never a public catalog fact.
CREATE SCHEMA edda_ingestion;
CREATE TABLE edda_ingestion.source_reference (
 id TEXT PRIMARY KEY CHECK(length(id)=64),
 provider TEXT NOT NULL CHECK(provider IN ('edsm','spansh')),
 manifest_sha256 TEXT NOT NULL CHECK(length(manifest_sha256)=64),
 output_sha256 TEXT NOT NULL CHECK(length(output_sha256)=64),
 upstream_sha256 TEXT NOT NULL CHECK(length(upstream_sha256)=64),
 normalizer_revision INTEGER NOT NULL CHECK(normalizer_revision BETWEEN 1 AND 65535),
 manifest JSONB NOT NULL,
 bytes BIGINT NOT NULL CHECK(bytes BETWEEN 1 AND 67108864),
 systems NUMERIC(20,0)[] NOT NULL CHECK(cardinality(systems) BETWEEN 1 AND 64),
 bodies BIGINT NOT NULL CHECK(bodies BETWEEN 0 AND 100000),
 created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE edda_ingestion.source_access (
 source_id TEXT PRIMARY KEY REFERENCES edda_ingestion.source_reference(id),
 directory TEXT,
 state TEXT NOT NULL CHECK(state IN ('available','missing','retired')),
 checked_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
 CHECK(state!='available' OR directory IS NOT NULL)
);
CREATE TABLE edda_ingestion.source_scope (
 source_id TEXT NOT NULL REFERENCES edda_ingestion.source_reference(id),
 system_address NUMERIC(20,0) NOT NULL,
 tier TEXT NOT NULL CHECK(tier IN ('system_coordinates','body_details','body_materials')),
 earliest_observed_at TIMESTAMPTZ,
 unknown_times BIGINT NOT NULL CHECK(unknown_times>=0),
 PRIMARY KEY(source_id,system_address,tier)
);
CREATE TABLE edda_ingestion.work (
 id TEXT PRIMARY KEY, request_key TEXT NOT NULL UNIQUE CHECK(length(request_key)=64),
 systems NUMERIC(20,0)[] NOT NULL CHECK(cardinality(systems) BETWEEN 1 AND 64),
 tier TEXT NOT NULL CHECK(tier IN ('system_coordinates','body_details','body_materials')),
 priority INTEGER NOT NULL CHECK(priority BETWEEN 0 AND 100), reasons TEXT[] NOT NULL CHECK(cardinality(reasons) BETWEEN 1 AND 16),
 policy_version TEXT NOT NULL CHECK(length(policy_version) BETWEEN 1 AND 128),
 required_generation BIGINT NOT NULL CHECK(required_generation>=0),
 required_revision INTEGER NOT NULL CHECK(required_revision BETWEEN 1 AND 65535),
 required_observed_after TIMESTAMPTZ,
 source_id TEXT REFERENCES edda_ingestion.source_reference(id),
 state TEXT NOT NULL CHECK(state IN ('queued','waiting_for_source','leased','retry_wait','complete','failed')),
 attempts INTEGER NOT NULL DEFAULT 0 CHECK(attempts BETWEEN 0 AND 5),
 max_attempts INTEGER NOT NULL CHECK(max_attempts BETWEEN 1 AND 5),
 fence BIGINT NOT NULL DEFAULT 0,
 worker_id TEXT, lease_until TIMESTAMPTZ,
 available_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
 retry_deadline TIMESTAMPTZ NOT NULL,
 max_bytes BIGINT NOT NULL CHECK(max_bytes BETWEEN 1 AND 67108864),
 max_bodies BIGINT NOT NULL CHECK(max_bodies BETWEEN 1 AND 100000),
 last_error TEXT CHECK(length(last_error)<=128),
 receipt JSONB,
 created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
 CHECK((state='leased')=(worker_id IS NOT NULL AND lease_until IS NOT NULL))
);
CREATE INDEX work_claim ON edda_ingestion.work(priority DESC,available_at,created_at) WHERE state IN ('queued','retry_wait','leased');
CREATE INDEX work_source_wait ON edda_ingestion.work(source_id) WHERE state='waiting_for_source';
CREATE TABLE edda_ingestion.attempt (
 job_id TEXT NOT NULL REFERENCES edda_ingestion.work(id),fence BIGINT NOT NULL,
 source_id TEXT NOT NULL REFERENCES edda_ingestion.source_reference(id),
 worker_id TEXT NOT NULL,started_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
 finished_at TIMESTAMPTZ,state TEXT NOT NULL CHECK(state IN ('running','complete','expired','retry_wait','failed','source_missing','cancelled')),
 checkpoint JSONB,error_code TEXT CHECK(length(error_code)<=128),
 PRIMARY KEY(job_id,fence)
);
REVOKE ALL ON SCHEMA edda_ingestion FROM PUBLIC;
REVOKE ALL ON ALL TABLES IN SCHEMA edda_ingestion FROM PUBLIC;
