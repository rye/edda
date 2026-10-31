-- Owner: edda-catalog. Source-relative retained coverage and bounded eviction.
CREATE TABLE edda_catalog.catalog_state (
    singleton BOOLEAN PRIMARY KEY DEFAULT true CHECK(singleton),
    generation BIGINT NOT NULL CHECK(generation>=0)
);
INSERT INTO edda_catalog.catalog_state SELECT true,CASE WHEN EXISTS(SELECT 1 FROM edda_catalog.source_artifact) THEN 1 ELSE 0 END;
ALTER TABLE edda_catalog.body_observation ADD COLUMN body_type TEXT;
ALTER TABLE edda_catalog.body_observation ADD COLUMN sub_type TEXT;
ALTER TABLE edda_catalog.body_observation ADD COLUMN materials_retained BOOLEAN NOT NULL DEFAULT true;
CREATE OR REPLACE VIEW edda_read.latest_body_observation AS
SELECT DISTINCT ON (o.body_id)
 o.artifact_key,o.body_id,o.observed_name,o.landable,o.arrival_distance_ls,o.temperature_k,
 o.observed_at,o.source_parent_chain,o.materials_supplied,a.provider,a.source_sha256,
 o.body_type,o.sub_type,o.materials_retained
FROM edda_catalog.body_observation o JOIN edda_catalog.source_artifact a USING(artifact_key)
ORDER BY o.body_id,o.observed_at DESC NULLS LAST,a.source_sha256 DESC,o.artifact_key DESC;

CREATE TABLE edda_catalog.source_system_coverage (
    artifact_key TEXT NOT NULL REFERENCES edda_catalog.source_artifact(artifact_key),
    system_id BIGINT NOT NULL REFERENCES edda_catalog.system_catalog(id),
    tier TEXT NOT NULL CHECK(tier IN ('system_coordinates','body_details','body_materials')),
    status TEXT NOT NULL CHECK(status IN ('unhydrated','partial','complete','evicted')),
    fields JSONB NOT NULL CHECK(jsonb_typeof(fields)='array'),
    reasons JSONB NOT NULL CHECK(jsonb_typeof(reasons)='array'),
    selection_policy TEXT NOT NULL,
    completed_at TIMESTAMPTZ,
    retained_generation BIGINT NOT NULL CHECK(retained_generation>=0),
    earliest_observed_at TIMESTAMPTZ,
    latest_observed_at TIMESTAMPTZ,
    unknown_observation_times BIGINT NOT NULL DEFAULT 0 CHECK(unknown_observation_times>=0),
    PRIMARY KEY(artifact_key,system_id,tier)
);
CREATE INDEX source_system_coverage_system ON edda_catalog.source_system_coverage(system_id,tier);
-- Legacy artifacts have verified EOF but not the new field/parent audit.
INSERT INTO edda_catalog.source_system_coverage
SELECT s.artifact_key,s.system_id,t.tier,
 CASE WHEN t.tier='system_coordinates' THEN 'complete'
      WHEN NOT EXISTS(SELECT 1 FROM edda_catalog.body_catalog b JOIN edda_catalog.body_observation o ON o.body_id=b.id WHERE b.system_id=s.system_id AND o.artifact_key=s.artifact_key) THEN 'unhydrated'
      ELSE 'partial' END,
 CASE WHEN t.tier='system_coordinates' THEN '["public_identity","coordinates"]'::jsonb ELSE '[]'::jsonb END,
 CASE WHEN t.tier='system_coordinates' THEN '[]'::jsonb ELSE '["legacy_import_field_coverage_unverified"]'::jsonb END,
 'legacy-exact-source-system-v1',a.imported_at,(SELECT generation FROM edda_catalog.catalog_state),
 CASE WHEN t.tier='system_coordinates' THEN NULL ELSE (SELECT min(o.observed_at) FROM edda_catalog.body_catalog b JOIN edda_catalog.body_observation o ON o.body_id=b.id WHERE b.system_id=s.system_id AND o.artifact_key=s.artifact_key) END,
 CASE WHEN t.tier='system_coordinates' THEN NULL ELSE (SELECT max(o.observed_at) FROM edda_catalog.body_catalog b JOIN edda_catalog.body_observation o ON o.body_id=b.id WHERE b.system_id=s.system_id AND o.artifact_key=s.artifact_key) END,
 CASE WHEN t.tier='system_coordinates' THEN 1 ELSE (SELECT count(*) FROM edda_catalog.body_catalog b JOIN edda_catalog.body_observation o ON o.body_id=b.id WHERE b.system_id=s.system_id AND o.artifact_key=s.artifact_key AND o.observed_at IS NULL) END
FROM edda_catalog.system_source s JOIN edda_catalog.source_artifact a USING(artifact_key)
CROSS JOIN (VALUES('system_coordinates'),('body_details'),('body_materials')) t(tier);

-- Operational projection only: no private coordinates, commander IDs or raw
-- journals. Not part of public catalog read grants. Cache owns policy; this
-- projection lets the catalog mutation port fail closed on stale protection.
CREATE SCHEMA edda_retention;
CREATE TABLE edda_retention.guard_snapshot (
    singleton BOOLEAN PRIMARY KEY DEFAULT true CHECK(singleton),
    revision BIGINT NOT NULL DEFAULT 0 CHECK(revision>=0),
    catalog_generation BIGINT,
    policy_version TEXT,
    complete BOOLEAN NOT NULL DEFAULT false,
    valid_until TIMESTAMPTZ
);
INSERT INTO edda_retention.guard_snapshot(singleton) VALUES(true);
CREATE TABLE edda_retention.system_guard (
    system_id BIGINT NOT NULL REFERENCES edda_catalog.system_catalog(id),
    reason TEXT NOT NULL CHECK(reason IN ('pin','commander_protected','active_lease')),
    PRIMARY KEY(system_id,reason)
);
CREATE TABLE edda_retention.eviction_plan (
    id TEXT PRIMARY KEY,
    catalog_generation BIGINT NOT NULL,
    protection_revision BIGINT NOT NULL,
    policy_version TEXT NOT NULL,
    tier TEXT NOT NULL CHECK(tier IN ('body_details','body_materials')),
    max_rows BIGINT NOT NULL CHECK(max_rows BETWEEN 1 AND 250000),
    estimated_rows BIGINT NOT NULL CHECK(estimated_rows>=0),
    expires_at TIMESTAMPTZ NOT NULL,
    state TEXT NOT NULL DEFAULT 'planned' CHECK(state IN ('planned','complete')),
    affected_rows BIGINT,
    resulting_generation BIGINT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE edda_retention.eviction_item (
    plan_id TEXT NOT NULL REFERENCES edda_retention.eviction_plan(id) ON DELETE CASCADE,
    system_id BIGINT NOT NULL REFERENCES edda_catalog.system_catalog(id),
    PRIMARY KEY(plan_id,system_id)
);
REVOKE ALL ON SCHEMA edda_retention FROM PUBLIC;
REVOKE ALL ON ALL TABLES IN SCHEMA edda_retention FROM PUBLIC;
REVOKE ALL ON ALL TABLES IN SCHEMA edda_catalog FROM PUBLIC;
