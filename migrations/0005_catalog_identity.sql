-- Owner: edda-catalog. Immutable public identity/coordinate evidence.
CREATE TABLE edda_catalog.system_identity_observation (
 artifact_key TEXT NOT NULL REFERENCES edda_catalog.source_artifact(artifact_key),
 system_id BIGINT NOT NULL REFERENCES edda_catalog.system_catalog(id),
 observed_name TEXT NOT NULL,provider_id TEXT,observed_at TIMESTAMPTZ,
 evidence_basis TEXT NOT NULL DEFAULT 'normalized_public_source' CHECK(evidence_basis IN ('normalized_public_source','legacy_public_projection')),
 x_ly DOUBLE PRECISION,y_ly DOUBLE PRECISION,z_ly DOUBLE PRECISION,
 PRIMARY KEY(artifact_key,system_id),
 CHECK(num_nonnulls(x_ly,y_ly,z_ly) IN(0,3)),
 CHECK((x_ly IS NULL AND y_ly IS NULL AND z_ly IS NULL) OR
       (x_ly>'-Infinity'::float8 AND x_ly<'Infinity'::float8 AND y_ly>'-Infinity'::float8 AND y_ly<'Infinity'::float8 AND z_ly>'-Infinity'::float8 AND z_ly<'Infinity'::float8))
);
INSERT INTO edda_catalog.system_identity_observation(artifact_key,system_id,observed_name,observed_at,x_ly,y_ly,z_ly,evidence_basis)
SELECT ss.artifact_key,ss.system_id,s.canonical_name,c.earliest_observed_at,p.x_ly,p.y_ly,p.z_ly,'legacy_public_projection'
FROM edda_catalog.system_source ss JOIN edda_catalog.system_catalog s ON s.id=ss.system_id
LEFT JOIN edda_catalog.system_positions p ON p.system_id=s.id
LEFT JOIN edda_catalog.source_system_coverage c ON c.artifact_key=ss.artifact_key AND c.system_id=s.id AND c.tier='system_coordinates';
CREATE TABLE edda_catalog.system_provider_alias (
 provider TEXT NOT NULL,external_key TEXT NOT NULL,
 system_id BIGINT NOT NULL REFERENCES edda_catalog.system_catalog(id),
 first_artifact_key TEXT NOT NULL REFERENCES edda_catalog.source_artifact(artifact_key),
 PRIMARY KEY(provider,external_key)
);
INSERT INTO edda_catalog.system_provider_alias
SELECT DISTINCT ON(a.provider,s.system_address) a.provider,'id64:'||s.system_address::text,s.id,ss.artifact_key
FROM edda_catalog.system_source ss JOIN edda_catalog.source_artifact a USING(artifact_key)
JOIN edda_catalog.system_catalog s ON s.id=ss.system_id ORDER BY a.provider,s.system_address,ss.artifact_key;
CREATE TABLE edda_catalog.body_identity_observation (
 artifact_key TEXT NOT NULL REFERENCES edda_catalog.source_artifact(artifact_key),
 body_id BIGINT NOT NULL REFERENCES edda_catalog.body_catalog(id),
 observed_name TEXT NOT NULL,provider_id TEXT,observed_at TIMESTAMPTZ,
 PRIMARY KEY(artifact_key,body_id)
);
INSERT INTO edda_catalog.body_identity_observation SELECT artifact_key,body_id,observed_name,NULL,observed_at FROM edda_catalog.body_observation;
CREATE TABLE edda_catalog.body_provider_alias (
 provider TEXT NOT NULL,system_id BIGINT NOT NULL,
 external_key TEXT NOT NULL,body_id BIGINT NOT NULL,
 first_artifact_key TEXT NOT NULL REFERENCES edda_catalog.source_artifact(artifact_key),
 PRIMARY KEY(provider,system_id,external_key),
 FOREIGN KEY(body_id,system_id) REFERENCES edda_catalog.body_catalog(id,system_id)
);
CREATE UNIQUE INDEX body_address_identity ON edda_catalog.body_catalog(body_address) WHERE body_address IS NOT NULL;
INSERT INTO edda_catalog.body_provider_alias
SELECT DISTINCT ON(a.provider,b.system_id,b.body_address) a.provider,b.system_id,'id64:'||b.body_address::text,b.id,o.artifact_key
FROM edda_catalog.body_catalog b JOIN edda_catalog.body_identity_observation o ON o.body_id=b.id
JOIN edda_catalog.source_artifact a USING(artifact_key) WHERE b.body_address IS NOT NULL
ORDER BY a.provider,b.system_id,b.body_address,o.artifact_key;
CREATE TABLE edda_catalog.position_selection (
 system_id BIGINT PRIMARY KEY REFERENCES edda_catalog.system_catalog(id),artifact_key TEXT NOT NULL,
 policy_version TEXT NOT NULL DEFAULT 'source-coordinate-v1',forced BOOLEAN NOT NULL DEFAULT false,
 FOREIGN KEY(artifact_key,system_id) REFERENCES edda_catalog.system_identity_observation(artifact_key,system_id)
);
INSERT INTO edda_catalog.position_selection(system_id,artifact_key)
SELECT DISTINCT ON(o.system_id) o.system_id,o.artifact_key FROM edda_catalog.system_identity_observation o
JOIN edda_catalog.source_artifact a USING(artifact_key) WHERE o.x_ly IS NOT NULL
ORDER BY o.system_id,o.observed_at DESC NULLS LAST,a.source_sha256 DESC,o.artifact_key DESC;
CREATE TABLE edda_catalog.position_correction_audit (
 id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,system_id BIGINT NOT NULL REFERENCES edda_catalog.system_catalog(id),
 selected_artifact_key TEXT NOT NULL REFERENCES edda_catalog.source_artifact(artifact_key),
 old_position JSONB,new_position JSONB NOT NULL,policy_version TEXT NOT NULL,reason TEXT NOT NULL,
 catalog_generation BIGINT NOT NULL,actor TEXT NOT NULL DEFAULT current_user,
 recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE edda_catalog.unresolved_public_entity (
 artifact_key TEXT NOT NULL REFERENCES edda_catalog.source_artifact(artifact_key),record_digest TEXT NOT NULL,
 entity_kind TEXT NOT NULL CHECK(entity_kind IN ('system','body')),
 system_id BIGINT REFERENCES edda_catalog.system_catalog(id),provider_id TEXT,normalized_record JSONB NOT NULL,reason TEXT NOT NULL,
 resolved_system_id BIGINT REFERENCES edda_catalog.system_catalog(id),resolved_body_id BIGINT REFERENCES edda_catalog.body_catalog(id),
 PRIMARY KEY(artifact_key,record_digest)
);
INSERT INTO edda_catalog.reconciliation_policy VALUES('source-coordinate-v1',
 'Newest known source observation, then source digest and artifact key; exact public identity only. Changes preserve source evidence and correction audit.');
CREATE INDEX unresolved_public_name ON edda_catalog.unresolved_public_entity(lower(normalized_record->>'name')) WHERE resolved_system_id IS NULL;
CREATE VIEW edda_read.unresolved_public_summary AS
SELECT q.artifact_key,a.provider,q.entity_kind,q.system_id,q.provider_id,
 left(q.normalized_record->>'name',512) AS reported_name,q.reason,
 CASE WHEN q.entity_kind='system' THEN q.resolved_system_id IS NOT NULL ELSE q.resolved_body_id IS NOT NULL END AS resolved
FROM edda_catalog.unresolved_public_entity q JOIN edda_catalog.source_artifact a USING(artifact_key);
REVOKE ALL ON ALL TABLES IN SCHEMA edda_catalog FROM PUBLIC;
