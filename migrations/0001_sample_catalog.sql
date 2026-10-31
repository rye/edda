-- Owner: edda-catalog. Dedicated Edda development database only.
CREATE EXTENSION IF NOT EXISTS cube WITH SCHEMA public;
CREATE SCHEMA IF NOT EXISTS edda_catalog;
CREATE SCHEMA IF NOT EXISTS edda_read;
CREATE TABLE IF NOT EXISTS edda_catalog.source_artifact (
    artifact_key TEXT PRIMARY KEY CHECK (artifact_key ~ '^[0-9a-f]{64}$'),
    provider TEXT NOT NULL,
    source_sha256 TEXT NOT NULL,
    output_sha256 TEXT NOT NULL,
    manifest JSONB NOT NULL,
    imported_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    coverage_status TEXT NOT NULL CHECK (coverage_status = 'partial')
);
CREATE TABLE IF NOT EXISTS edda_catalog.system_catalog (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    system_address NUMERIC(20,0) NOT NULL UNIQUE CHECK (system_address BETWEEN 0 AND 18446744073709551615),
    canonical_name TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS edda_catalog.system_positions (
    system_id BIGINT PRIMARY KEY REFERENCES edda_catalog.system_catalog(id) ON DELETE RESTRICT,
    x_ly DOUBLE PRECISION NOT NULL CHECK (x_ly > '-Infinity'::float8 AND x_ly < 'Infinity'::float8),
    y_ly DOUBLE PRECISION NOT NULL CHECK (y_ly > '-Infinity'::float8 AND y_ly < 'Infinity'::float8),
    z_ly DOUBLE PRECISION NOT NULL CHECK (z_ly > '-Infinity'::float8 AND z_ly < 'Infinity'::float8)
);
CREATE INDEX IF NOT EXISTS system_positions_gist ON edda_catalog.system_positions USING gist (public.cube(ARRAY[x_ly,y_ly,z_ly]));
CREATE TABLE IF NOT EXISTS edda_catalog.system_source (
    artifact_key TEXT NOT NULL REFERENCES edda_catalog.source_artifact(artifact_key),
    system_id BIGINT NOT NULL REFERENCES edda_catalog.system_catalog(id),
    PRIMARY KEY (artifact_key,system_id)
);
CREATE TABLE IF NOT EXISTS edda_catalog.body_catalog (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    system_id BIGINT NOT NULL REFERENCES edda_catalog.system_catalog(id),
    game_body_id BIGINT NOT NULL CHECK (game_body_id >= 0),
    body_address NUMERIC(20,0) CHECK (body_address BETWEEN 0 AND 18446744073709551615),
    canonical_name TEXT NOT NULL,
    UNIQUE(system_id,game_body_id)
);
CREATE TABLE IF NOT EXISTS edda_catalog.body_observation (
    artifact_key TEXT NOT NULL REFERENCES edda_catalog.source_artifact(artifact_key),
    body_id BIGINT NOT NULL REFERENCES edda_catalog.body_catalog(id),
    observed_name TEXT NOT NULL,
    landable BOOLEAN,
    arrival_distance_ls DOUBLE PRECISION CHECK (arrival_distance_ls >= 0 AND arrival_distance_ls < 'Infinity'::float8),
    temperature_k DOUBLE PRECISION CHECK (temperature_k >= 0 AND temperature_k < 'Infinity'::float8),
    observed_at TIMESTAMPTZ,
    source_parent_chain JSONB,
    materials_supplied BOOLEAN NOT NULL,
    PRIMARY KEY (artifact_key,body_id)
);
CREATE TABLE IF NOT EXISTS edda_catalog.body_material_observation (
    artifact_key TEXT NOT NULL,
    body_id BIGINT NOT NULL,
    material_key TEXT NOT NULL CHECK (material_key = lower(material_key) AND material_key <> ''),
    percent DOUBLE PRECISION NOT NULL CHECK (percent BETWEEN 0 AND 100),
    PRIMARY KEY (artifact_key,body_id,material_key),
    FOREIGN KEY (artifact_key,body_id) REFERENCES edda_catalog.body_observation(artifact_key,body_id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS body_catalog_system ON edda_catalog.body_catalog(system_id);
CREATE INDEX IF NOT EXISTS body_material_lookup ON edda_catalog.body_material_observation(material_key,body_id);
-- Prototype whole-observation projection. Preserve alternative observations;
-- material composition always joins to the same observation as landability.
CREATE OR REPLACE VIEW edda_read.latest_body_observation AS
SELECT DISTINCT ON (o.body_id) o.*, a.provider, a.source_sha256
FROM edda_catalog.body_observation o
JOIN edda_catalog.source_artifact a USING(artifact_key)
ORDER BY o.body_id, o.observed_at DESC NULLS LAST, a.source_sha256 DESC, o.artifact_key DESC;
CREATE OR REPLACE VIEW edda_read.material_bodies AS
SELECT sc.system_address::text, sc.canonical_name AS system_name,
       sp.x_ly,sp.y_ly,sp.z_ly,b.id AS body_id,b.game_body_id,
       o.observed_name AS body_name,o.landable,o.arrival_distance_ls,o.temperature_k,
       m.material_key,m.percent,o.observed_at,o.provider,o.source_sha256
FROM edda_catalog.system_catalog sc
JOIN edda_catalog.system_positions sp ON sp.system_id=sc.id
JOIN edda_catalog.body_catalog b ON b.system_id=sc.id
JOIN edda_read.latest_body_observation o ON o.body_id=b.id
JOIN edda_catalog.body_material_observation m ON m.body_id=o.body_id AND m.artifact_key=o.artifact_key;
REVOKE ALL ON SCHEMA edda_catalog FROM PUBLIC;
REVOKE ALL ON ALL TABLES IN SCHEMA edda_catalog FROM PUBLIC;
