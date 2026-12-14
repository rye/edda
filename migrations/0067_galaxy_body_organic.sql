-- Species that public exobiology scans reported on a body, one row per body and
-- species. Fixed-width columns come first. The body's name and class are in its
-- entity row or system record, found through system_address and body_id.
--
-- The primary key also finds every species of one body and, for a caller that only
-- needs proof of a visit on foot, the times of its scans.
CREATE TABLE edda_galaxy.body_organic (
	first_observed_at timestamptz NOT NULL,
	last_observed_at timestamptz NOT NULL,
	system_address text NOT NULL,
	body_id numeric(20,0) NOT NULL,
	species text NOT NULL,
	genus text NOT NULL,
	variant text,
	PRIMARY KEY (system_address, body_id, species)
);

COMMENT ON TABLE edda_galaxy.body_organic IS
	'Species that Live exobiology scans reported on a body. Not a complete list for the body.';
COMMENT ON COLUMN edda_galaxy.body_organic.first_observed_at IS
	'Oldest reported Log or Sample scan of this species on this body. Somebody was on the surface then.';
COMMENT ON COLUMN edda_galaxy.body_organic.last_observed_at IS
	'Newest reported Log or Sample scan of this species on this body.';
COMMENT ON COLUMN edda_galaxy.body_organic.species IS
	'Game symbol as reported, such as $Codex_Ent_Bacterial_01_Name;';
COMMENT ON COLUMN edda_galaxy.body_organic.genus IS
	'Game symbol as reported, spelled as in body_signal.genuses.';
COMMENT ON COLUMN edda_galaxy.body_organic.variant IS
	'Game symbol of the color variant. Null if no report named one.';

REVOKE ALL ON edda_galaxy.body_organic FROM PUBLIC;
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
			EXECUTE format('GRANT SELECT ON edda_galaxy.body_organic TO %I',reader_name);
		END IF;
	END IF;
END $$;
