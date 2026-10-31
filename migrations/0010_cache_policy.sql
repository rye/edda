-- Owner: edda-cache. No private interest/demand relation is public catalog data.
CREATE SCHEMA edda_cache;
CREATE TABLE edda_cache.policy (
 singleton BOOLEAN PRIMARY KEY DEFAULT true CHECK(singleton),revision BIGINT NOT NULL,
 config JSONB NOT NULL,changed_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE edda_cache.interest (
 commander_id TEXT PRIMARY KEY,
 source_generation TEXT NOT NULL CHECK(length(source_generation)=64),source_revision NUMERIC(20,0) NOT NULL,
 projection JSONB NOT NULL,revision BIGINT NOT NULL,
 updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE edda_cache.pin (
 system_id BIGINT PRIMARY KEY REFERENCES edda_catalog.system_catalog(id),
 created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE edda_cache.principal_rate (
 principal_id TEXT PRIMARY KEY,window_started TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
 requests INTEGER NOT NULL CHECK(requests>=0)
);
CREATE TABLE edda_cache.demand (
 id TEXT PRIMARY KEY,principal_id TEXT NOT NULL,request JSONB NOT NULL,
 request_hash TEXT NOT NULL CHECK(length(request_hash)=64),
 policy_revision BIGINT NOT NULL,required_generation BIGINT NOT NULL,
 frozen_policy JSONB NOT NULL,
 systems NUMERIC(20,0)[] NOT NULL CHECK(cardinality(systems)<=64),
 reserved_bytes BIGINT NOT NULL CHECK(reserved_bytes BETWEEN 1 AND 4294967296),
 created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),expires_at TIMESTAMPTZ NOT NULL,
 state TEXT NOT NULL CHECK(state IN ('active','expired')),
 checked_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
 phase TEXT NOT NULL CHECK(phase IN ('queued','waiting_for_source','processed','retained','budget_deferred'))
);
CREATE TABLE edda_cache.demand_work (
 demand_id TEXT NOT NULL REFERENCES edda_cache.demand(id),
 job_id TEXT NOT NULL REFERENCES edda_ingestion.work(id),
 system_address NUMERIC(20,0) NOT NULL,
 PRIMARY KEY(demand_id,system_address)
);
CREATE INDEX demand_active ON edda_cache.demand(principal_id,expires_at) WHERE state='active';
CREATE INDEX demand_scope ON edda_cache.demand((request->>'tier'),expires_at) WHERE state='active';
CREATE TABLE edda_cache.demand_key (
 principal_id TEXT NOT NULL,idempotency_hash TEXT NOT NULL CHECK(length(idempotency_hash)=64),
 request_hash TEXT NOT NULL CHECK(length(request_hash)=64),demand_id TEXT NOT NULL REFERENCES edda_cache.demand(id),
 PRIMARY KEY(principal_id,idempotency_hash)
);
REVOKE ALL ON SCHEMA edda_cache FROM PUBLIC;
REVOKE ALL ON ALL TABLES IN SCHEMA edda_cache FROM PUBLIC;
