-- Snapshot generations of the galaxy explorer's X/Z tile quadtree. Readers
-- name a generation in every tile read, so a view never mixes two.
CREATE TABLE edda_galaxy.explorer_generation (
	generation bigint PRIMARY KEY CHECK (generation > 0),
	started_at timestamptz NOT NULL,
	completed_at timestamptz,
	format smallint NOT NULL CHECK (format > 0),
	status text NOT NULL CHECK (status IN ('building', 'ready')),
	manifest jsonb NOT NULL DEFAULT '{}'
);

-- One gzip payload per tile. Fixed-width columns come first.
CREATE TABLE edda_galaxy.explorer_tile (
	generation bigint NOT NULL,
	systems bigint NOT NULL CHECK (systems >= 0),
	x integer NOT NULL CHECK (x >= 0),
	z integer NOT NULL CHECK (z >= 0),
	level smallint NOT NULL CHECK (level BETWEEN 0 AND 13),
	kind smallint NOT NULL CHECK (kind IN (1, 2)),
	payload bytea NOT NULL,
	PRIMARY KEY (generation, level, x, z)
);
-- The payload is already compressed.
ALTER TABLE edda_galaxy.explorer_tile ALTER COLUMN payload SET STORAGE EXTERNAL;

REVOKE ALL ON edda_galaxy.explorer_generation, edda_galaxy.explorer_tile FROM PUBLIC;
DO $$
DECLARE reader_name text;
BEGIN
	IF to_regclass('edda_runtime.role_binding') IS NOT NULL THEN
		EXECUTE 'SELECT roles->>''public_reader'' FROM edda_runtime.role_binding WHERE singleton' INTO reader_name;
		IF reader_name IS NOT NULL THEN
			IF NOT EXISTS (
				SELECT 1 FROM pg_roles WHERE rolname=reader_name
					AND NOT (rolsuper OR rolcreatedb OR rolcreaterole OR rolreplication OR rolbypassrls)
			) THEN
				RAISE EXCEPTION 'unsafe galaxy reader role';
			END IF;
			EXECUTE format('GRANT SELECT ON edda_galaxy.explorer_generation, edda_galaxy.explorer_tile TO %I',reader_name);
		END IF;
	END IF;
END $$;
