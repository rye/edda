-- Owner: edda-catalog. Extends public facts without changing private journals.
CREATE TABLE edda_catalog.material_definition (
    material_key TEXT PRIMARY KEY,
    category TEXT NOT NULL CHECK (category IN ('raw','manufactured','encoded')),
    grade SMALLINT CHECK (grade BETWEEN 1 AND 5),
    registry_version TEXT NOT NULL
);
INSERT INTO edda_catalog.material_definition(material_key,category,grade,registry_version)
SELECT name,'raw',grade,'edcd-raw-2026-10-25-v1' FROM (VALUES
 ('antimony',4),('arsenic',2),('boron',3),('cadmium',3),('carbon',1),
 ('chromium',2),('germanium',2),('iron',1),('lead',1),('manganese',2),
 ('mercury',3),('molybdenum',3),('nickel',1),('niobium',3),('phosphorus',1),
 ('polonium',4),('rhenium',1),('ruthenium',4),('selenium',4),('sulphur',1),
 ('technetium',4),('tellurium',4),('tin',3),('tungsten',3),('vanadium',2),
 ('yttrium',4),('zinc',2),('zirconium',2)
) AS source(name,grade);
CREATE TABLE edda_catalog.unresolved_material_observation (
    artifact_key TEXT NOT NULL,
    body_id BIGINT NOT NULL,
    provider_material_key TEXT NOT NULL,
    percent DOUBLE PRECISION NOT NULL CHECK (percent BETWEEN 0 AND 100),
    reason TEXT NOT NULL DEFAULT 'unknown_canonical_material',
    PRIMARY KEY(artifact_key,body_id,provider_material_key),
    FOREIGN KEY(artifact_key,body_id) REFERENCES edda_catalog.body_observation(artifact_key,body_id) ON DELETE CASCADE
);
INSERT INTO edda_catalog.unresolved_material_observation(artifact_key,body_id,provider_material_key,percent)
SELECT m.artifact_key,m.body_id,m.material_key,m.percent FROM edda_catalog.body_material_observation m
LEFT JOIN edda_catalog.material_definition d USING(material_key) WHERE d.material_key IS NULL;
DELETE FROM edda_catalog.body_material_observation m
WHERE NOT EXISTS(SELECT 1 FROM edda_catalog.material_definition d WHERE d.material_key=m.material_key);
ALTER TABLE edda_catalog.body_material_observation ADD CONSTRAINT canonical_material
    FOREIGN KEY(material_key) REFERENCES edda_catalog.material_definition(material_key);

CREATE TABLE edda_catalog.system_name_alias (
    system_id BIGINT NOT NULL REFERENCES edda_catalog.system_catalog(id),
    normalized_name TEXT NOT NULL,
    observed_name TEXT NOT NULL,
    artifact_key TEXT NOT NULL REFERENCES edda_catalog.source_artifact(artifact_key),
    PRIMARY KEY(system_id,normalized_name,artifact_key)
);
CREATE INDEX system_name_alias_lookup ON edda_catalog.system_name_alias(normalized_name);
INSERT INTO edda_catalog.system_name_alias
SELECT s.id,lower(s.canonical_name),s.canonical_name,p.artifact_key
FROM edda_catalog.system_catalog s JOIN edda_catalog.system_source p ON p.system_id=s.id;
CREATE TABLE edda_catalog.body_name_alias (
    body_id BIGINT NOT NULL REFERENCES edda_catalog.body_catalog(id),
    observed_name TEXT NOT NULL,
    artifact_key TEXT NOT NULL REFERENCES edda_catalog.source_artifact(artifact_key),
    PRIMARY KEY(body_id,observed_name,artifact_key)
);
INSERT INTO edda_catalog.body_name_alias SELECT body_id,observed_name,artifact_key FROM edda_catalog.body_observation;

ALTER TABLE edda_catalog.body_catalog ADD CONSTRAINT body_system_identity UNIQUE(id,system_id);
CREATE TABLE edda_catalog.body_parent_observation (
    artifact_key TEXT NOT NULL,
    system_id BIGINT NOT NULL,
    child_body_id BIGINT NOT NULL,
    depth INTEGER NOT NULL CHECK (depth>=0),
    parent_kind TEXT NOT NULL,
    parent_game_body_id NUMERIC(20,0) NOT NULL CHECK(parent_game_body_id BETWEEN 0 AND 18446744073709551615),
    parent_body_id BIGINT,
    PRIMARY KEY(artifact_key,child_body_id,depth),
    FOREIGN KEY(artifact_key,child_body_id) REFERENCES edda_catalog.body_observation(artifact_key,body_id) ON DELETE CASCADE,
    FOREIGN KEY(child_body_id,system_id) REFERENCES edda_catalog.body_catalog(id,system_id),
    FOREIGN KEY(parent_body_id,system_id) REFERENCES edda_catalog.body_catalog(id,system_id),
    CHECK(parent_body_id IS NULL OR parent_body_id<>child_body_id)
);
-- Resolve only declared same-system identities. Missing barycenters stay NULL.
INSERT INTO edda_catalog.body_parent_observation
SELECT o.artifact_key,b.system_id,b.id,p.ordinality::integer-1,e.key,e.value::numeric,parent.id
FROM edda_catalog.body_observation o
JOIN edda_catalog.body_catalog b ON b.id=o.body_id
CROSS JOIN LATERAL jsonb_array_elements(o.source_parent_chain) WITH ORDINALITY p(value,ordinality)
CROSS JOIN LATERAL jsonb_each_text(p.value) e(key,value)
LEFT JOIN edda_catalog.body_catalog parent ON parent.system_id=b.system_id AND parent.game_body_id::numeric=e.value::numeric;

CREATE TABLE edda_catalog.reconciliation_policy (
    version TEXT PRIMARY KEY,
    description TEXT NOT NULL
);
INSERT INTO edda_catalog.reconciliation_policy VALUES('whole-observation-v1',
 'Source observed_at descending (unknown last), then source digest and artifact key; whole-body observation, no ingestion-time precedence');
REVOKE ALL ON ALL TABLES IN SCHEMA edda_catalog FROM PUBLIC;
