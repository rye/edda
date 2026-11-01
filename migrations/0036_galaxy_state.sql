-- Permanent public galaxy state. Deliberately independent of edda_catalog eviction.
CREATE SCHEMA IF NOT EXISTS edda_galaxy;
REVOKE ALL ON SCHEMA edda_galaxy FROM PUBLIC;
CREATE TABLE IF NOT EXISTS edda_galaxy.migration (
 version integer PRIMARY KEY,
 checksum text NOT NULL,
 shape jsonb NOT NULL
);
CREATE TABLE IF NOT EXISTS edda_galaxy.evidence (
 hash text PRIMARY KEY,
 observed_at timestamptz NOT NULL,
 source text NOT NULL,
 refs bigint NOT NULL DEFAULT 0 CHECK (refs >= 0),
 received_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX IF NOT EXISTS galaxy_evidence_retention ON edda_galaxy.evidence(received_at,hash) WHERE refs=0;
-- One tuple per entity, not per field or per commodity. Provenance values are
-- [canonical UTC observation time, deterministic semantic hash, source].
-- Compact provenance: v[0] is the shared base; x maps only exceptional
-- field names to small integer indices into v.
CREATE TABLE IF NOT EXISTS edda_galaxy.entity (
 world text NOT NULL CHECK(world IN ('live','legacy','unknown')),
 kind text NOT NULL CHECK(kind IN ('system','body','station')),
 key text NOT NULL,
 data jsonb NOT NULL DEFAULT '{}',
 provenance jsonb NOT NULL DEFAULT '{"x":{},"v":[]}' ,
 PRIMARY KEY(world,kind,key)
);
CREATE INDEX IF NOT EXISTS galaxy_system_name ON edda_galaxy.entity ((data->>'name')) WHERE world='live' AND kind='system';
CREATE INDEX IF NOT EXISTS galaxy_system_xy ON edda_galaxy.entity USING gist
 (point((data->'coords'->>0)::float8,(data->'coords'->>1)::float8))
 WHERE world='live' AND kind='system' AND data ? 'coords';
CREATE INDEX IF NOT EXISTS galaxy_station_system ON edda_galaxy.entity ((data->'position'->>'system')) WHERE world='live' AND kind='station';
REVOKE ALL ON ALL TABLES IN SCHEMA edda_galaxy FROM PUBLIC;
-- Existing deployments bind a restricted public reader. Do not create login
-- roles or grant any write/evidence access. Standalone users use grant_reader.
DO $$
DECLARE reader_name text;
BEGIN
 IF to_regclass('edda_runtime.role_binding') IS NOT NULL THEN
  EXECUTE 'SELECT roles->>''public_reader'' FROM edda_runtime.role_binding WHERE singleton' INTO reader_name;
  IF reader_name IS NOT NULL THEN
   IF NOT EXISTS(SELECT 1 FROM pg_roles WHERE rolname=reader_name AND NOT(rolsuper OR rolcreatedb OR rolcreaterole OR rolreplication OR rolbypassrls)) THEN
    RAISE EXCEPTION 'unsafe galaxy reader role';
   END IF;
   EXECUTE format('GRANT USAGE ON SCHEMA edda_galaxy TO %I',reader_name);
   EXECUTE format('GRANT SELECT ON edda_galaxy.entity TO %I',reader_name);
  END IF;
 END IF;
END $$;

-- Gzip JSON chunks retain the complete baseline, including unprojected body,
-- shipyard and outfitting facts. Only the current per-system reference is indexed.
CREATE TABLE IF NOT EXISTS edda_galaxy.baseline_chunk (
 hash text PRIMARY KEY,
 payload bytea NOT NULL,
 raw_bytes integer NOT NULL CHECK(raw_bytes>0 AND raw_bytes<=67108864),
 raw_system_bytes integer NOT NULL CHECK(raw_system_bytes>0),
 entries integer NOT NULL CHECK(entries BETWEEN 1 AND 64),
 refs integer NOT NULL DEFAULT 0 CHECK(refs>=0 AND refs<=entries)
);
ALTER TABLE edda_galaxy.baseline_chunk ALTER COLUMN payload SET STORAGE EXTERNAL;
CREATE TABLE IF NOT EXISTS edda_galaxy.baseline_system (
 address text PRIMARY KEY,
 chunk text NOT NULL REFERENCES edda_galaxy.baseline_chunk(hash),
 ordinal integer NOT NULL CHECK(ordinal>=0 AND ordinal<64)
);
CREATE INDEX IF NOT EXISTS galaxy_baseline_fragmented ON edda_galaxy.baseline_chunk(hash) WHERE refs>0 AND refs<entries;
CREATE INDEX IF NOT EXISTS galaxy_baseline_unused ON edda_galaxy.baseline_chunk(hash) WHERE refs=0;
REVOKE ALL ON edda_galaxy.baseline_chunk,edda_galaxy.baseline_system FROM PUBLIC;
DO $$
DECLARE reader_name text;
BEGIN
 IF to_regclass('edda_runtime.role_binding') IS NOT NULL THEN
  EXECUTE 'SELECT roles->>''public_reader'' FROM edda_runtime.role_binding WHERE singleton' INTO reader_name;
  IF reader_name IS NOT NULL THEN
   EXECUTE format('GRANT SELECT ON edda_galaxy.baseline_chunk,edda_galaxy.baseline_system TO %I',reader_name);
  END IF;
 END IF;
END $$;
