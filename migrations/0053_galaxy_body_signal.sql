-- One projection row per observed body or ring. Empty snapshots keep clocks
-- in the same row to prevent older observations from resurrecting signals.
CREATE TABLE edda_galaxy.body_signal (
	system_address text NOT NULL,
	body_id numeric(20,0) NOT NULL,
	ring_name text,
	x double precision NOT NULL,
	y double precision NOT NULL,
	z double precision NOT NULL,
	body_type text,
	sub_type text,
	landable boolean,
	gravity_g double precision,
	atmosphere_type text,
	surface_temperature_k double precision,
	distance_to_arrival_ls double precision,
	reserve_level text,
	signal_counts jsonb,
	genuses text[],
	counts_at text COLLATE "C",
	genuses_at text COLLATE "C",
	counts_source smallint,
	genuses_source smallint,
	PRIMARY KEY (system_address, body_id)
);

CREATE INDEX galaxy_body_signal_xz ON edda_galaxy.body_signal USING gist (point(x, z));

REVOKE ALL ON edda_galaxy.body_signal FROM PUBLIC;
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
			EXECUTE format('GRANT SELECT ON edda_galaxy.body_signal TO %I',reader_name);
		END IF;
	END IF;
END $$;
