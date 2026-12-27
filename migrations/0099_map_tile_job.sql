-- Owner: edd-galaxy. What administrators ask of the map's tiles, and how far the maintenance
-- service is with it. One row. The tiles themselves stay out of the dashboard's reach.
CREATE TABLE edda_galaxy.tile_job (
	singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
	-- The dashboard writes these. `every_days` is how old the map may get before the next
	-- build starts by itself. Null is never.
	command text CHECK (command IN ('measure', 'build', 'stop', 'discard', 'publish', 'roll_back', 'remove')),
	-- The generation that the administrator saw, to discard, publish, remove or go back from it.
	generation bigint,
	unscanned_check text CHECK (unscanned_check IN ('bodies', 'totals')),
	commanded_at timestamptz,
	every_days smallint CHECK (every_days IN (7, 14, 28)),
	-- The maintenance service writes the rest. A command waits until `answered_at` is its
	-- `commanded_at`.
	answered_at timestamptz,
	-- Why the last command was not carried out, as a code. An error's text can name files.
	refusal text CHECK (refusal ~ '^[a-z_]{1,40}$'),
	-- A build should run, also after a restart. Without a generation it is a new one.
	is_wanted boolean NOT NULL DEFAULT false,
	wanted_generation bigint,
	is_automatic boolean NOT NULL DEFAULT false,
	wanted_check text CHECK (wanted_check IN ('bodies', 'totals')),
	-- Left behind by a service that ended without stopping its build, and how often it did.
	is_running boolean NOT NULL DEFAULT false,
	attempts smallint NOT NULL DEFAULT 0,
	-- When a build last started, or was given up. The next automatic one counts from here.
	tried_at timestamptz,
	failure text CHECK (failure ~ '^[a-z_]{1,40}$'),
	-- After giving up. A cleanup that is left over is not tried by itself before this.
	retry_at timestamptz,
	-- What the last sample of the stored systems says about time and space.
	estimate jsonb,
	-- What the page shows.
	status jsonb
);
REVOKE ALL ON edda_galaxy.tile_job FROM PUBLIC;
INSERT INTO edda_galaxy.tile_job DEFAULT VALUES;

-- A login that may ask for dumps may also ask for tiles.
DO $$
DECLARE login text;
BEGIN
	FOR login IN
		SELECT DISTINCT quote_ident(r.rolname)
		FROM pg_attribute a CROSS JOIN LATERAL aclexplode(a.attacl) AS granted
		JOIN pg_roles r ON r.oid = granted.grantee
		WHERE a.attrelid = 'edda_galaxy.spansh_request'::regclass
			AND a.attname = 'requested_at' AND granted.privilege_type = 'UPDATE'
	LOOP
		EXECUTE 'GRANT SELECT, UPDATE (command, generation, unscanned_check, commanded_at, every_days)
			ON edda_galaxy.tile_job TO ' || login;
	END LOOP;
END $$;
