-- Owner: edda-catalog. Explicit active normalization per immutable source/system.
ALTER TABLE edda_catalog.source_artifact ADD COLUMN normalizer_revision INTEGER NOT NULL DEFAULT 1 CHECK(normalizer_revision BETWEEN 1 AND 65535);
ALTER TABLE edda_catalog.source_artifact ADD COLUMN source_snapshot_key TEXT NOT NULL DEFAULT '';
UPDATE edda_catalog.source_artifact SET normalizer_revision=coalesce((manifest->>'normalizer_revision')::integer,(manifest->>'format_version')::integer,1),source_snapshot_key=source_sha256||':'||coalesce(manifest->>'public_system_sha256','');
CREATE INDEX source_snapshot_revision ON edda_catalog.source_artifact(provider,source_snapshot_key,normalizer_revision);
CREATE TABLE edda_catalog.source_projection_activation (
 provider TEXT NOT NULL,source_snapshot_key TEXT NOT NULL,
 system_id BIGINT NOT NULL REFERENCES edda_catalog.system_catalog(id),
 family TEXT NOT NULL CHECK(family IN ('system','body')),
 active_revision INTEGER CHECK(active_revision BETWEEN 1 AND 65535),
 PRIMARY KEY(provider,source_snapshot_key,system_id,family)
);
-- NULL preserves legacy selection until a verified per-system reconciliation
-- switches the projection atomically with names/coordinates/coverage.
INSERT INTO edda_catalog.source_projection_activation(provider,source_snapshot_key,system_id,family)
SELECT DISTINCT a.provider,a.source_snapshot_key,s.system_id,f.family FROM edda_catalog.system_source s
JOIN edda_catalog.source_artifact a USING(artifact_key) CROSS JOIN (VALUES('system'),('body')) f(family);
CREATE VIEW edda_read.active_system_identity_observation AS
SELECT o.* FROM edda_catalog.system_identity_observation o
JOIN edda_catalog.source_artifact a USING(artifact_key)
LEFT JOIN edda_catalog.source_projection_activation p ON p.provider=a.provider AND p.source_snapshot_key=a.source_snapshot_key AND p.system_id=o.system_id AND p.family='system'
WHERE (p.active_revision IS NULL OR a.normalizer_revision=p.active_revision)
AND (coalesce(a.manifest->'projection_families','["system","body"]'::jsonb) ? 'system');
CREATE VIEW edda_read.active_body_identity_observation AS
SELECT o.* FROM edda_catalog.body_identity_observation o
JOIN edda_catalog.body_catalog b ON b.id=o.body_id JOIN edda_catalog.source_artifact a USING(artifact_key)
LEFT JOIN edda_catalog.source_projection_activation p ON p.provider=a.provider AND p.source_snapshot_key=a.source_snapshot_key AND p.system_id=b.system_id AND p.family='body'
WHERE p.active_revision IS NULL OR a.normalizer_revision=p.active_revision;
CREATE OR REPLACE VIEW edda_read.latest_body_observation AS
SELECT DISTINCT ON (o.body_id)
 o.artifact_key,o.body_id,o.observed_name,o.landable,o.arrival_distance_ls,o.temperature_k,
 o.observed_at,o.source_parent_chain,o.materials_supplied,a.provider,a.source_sha256,
 o.body_type,o.sub_type,o.materials_retained,a.normalizer_revision
FROM edda_catalog.body_observation o JOIN edda_catalog.body_catalog b ON b.id=o.body_id
JOIN edda_catalog.source_artifact a USING(artifact_key)
LEFT JOIN edda_catalog.source_projection_activation p ON p.provider=a.provider AND p.source_snapshot_key=a.source_snapshot_key AND p.system_id=b.system_id AND p.family='body'
WHERE (p.active_revision IS NULL OR a.normalizer_revision=p.active_revision)
AND (coalesce(a.manifest->'projection_families','["system","body"]'::jsonb) ? 'body')
ORDER BY o.body_id,o.observed_at DESC NULLS LAST,a.source_snapshot_key DESC,o.artifact_key DESC;
ALTER TABLE edda_catalog.position_correction_audit ALTER COLUMN new_position DROP NOT NULL;
INSERT INTO edda_catalog.reconciliation_policy VALUES
 ('whole-observation-v2','Activate a verified normalizer revision per source snapshot/system/body family, then newest source time and snapshot/artifact tie-break. Unknowns remain unknown.'),
 ('source-coordinate-v2','Active verified source/system normalization first, then source time and snapshot/artifact tie-break; invalidated parser coordinates are audited, not retained as current.');
REVOKE ALL ON ALL TABLES IN SCHEMA edda_catalog FROM PUBLIC;
