-- Sparse public estimates. Fixed-width columns come first.
CREATE TABLE edda_galaxy.body_value (
	x double precision NOT NULL,
	y double precision NOT NULL,
	z double precision NOT NULL,
	earth_masses double precision NOT NULL,
	distance_to_arrival_ls double precision,
	est_value_unmapped bigint NOT NULL,
	est_value_mapped bigint NOT NULL,
	observed_at timestamptz NOT NULL,
	source smallint NOT NULL CHECK (source BETWEEN 1 AND 3),
	system_address text NOT NULL,
	body_id numeric(20,0) NOT NULL,
	sub_type text NOT NULL,
	terraform_state text,
	PRIMARY KEY (system_address, body_id)
);

-- No estimate-ordered index: with LIMIT, the planner can prefer walking it
-- over the spatial index and then filter every row of a sparse region.
CREATE INDEX galaxy_body_value_xz ON edda_galaxy.body_value USING gist (point(x, z));

REVOKE ALL ON edda_galaxy.body_value FROM PUBLIC;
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
			EXECUTE format('GRANT SELECT ON edda_galaxy.body_value TO %I',reader_name);
		END IF;
	END IF;
END $$;
