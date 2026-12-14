-- Reported footfall on landable planets, from public Scan messages and other
-- footfall evidence. Fixed-width columns come first. Names, class, gravity and
-- atmosphere are in the body entity row, found through system_address and body_id.
--
-- A footfalled body is never a search target again, so its row keeps only its
-- identity and the latest observation time. The CHECK makes that one form
-- canonical: the stored state does not depend on the order of observations.
CREATE TABLE edda_galaxy.body_footfall (
	x double precision,
	y double precision,
	z double precision,
	distance_to_arrival_ls double precision,
	observed_at timestamptz NOT NULL,
	footfalled boolean NOT NULL,
	was_discovered boolean,
	was_mapped boolean,
	system_address text NOT NULL,
	body_id numeric(20,0) NOT NULL,
	PRIMARY KEY (system_address, body_id),
	CONSTRAINT body_footfall_state CHECK (
		CASE WHEN footfalled
			THEN num_nonnulls(x, y, z, distance_to_arrival_ls, was_discovered, was_mapped) = 0
			ELSE num_nulls(x, y, z) = 0
		END
	)
);

-- The nearest-target search reads only bodies with no reported footfall.
CREATE INDEX galaxy_body_footfall_xz ON edda_galaxy.body_footfall USING gist (point(x, z))
	WHERE NOT footfalled;
-- Retention deletes the oldest observations first, a few per write. BRIN would
-- lose its selectivity here: new rows reuse the space of deleted ones, and the
-- block ranges keep their old minimum.
CREATE INDEX galaxy_body_footfall_observed ON edda_galaxy.body_footfall (observed_at);

REVOKE ALL ON edda_galaxy.body_footfall FROM PUBLIC;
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
			EXECUTE format('GRANT SELECT ON edda_galaxy.body_footfall TO %I',reader_name);
		END IF;
	END IF;
END $$;
