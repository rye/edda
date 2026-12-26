-- Owner: edd-galaxy. Requests for the monthly dump too, which wait behind a long import.
-- Programs from before this can keep running: each still finds the columns and the two kinds
-- of dump that it knows. The dashboard adds the row of the month with the first request.
ALTER TABLE edda_galaxy.spansh_request
	DROP CONSTRAINT IF EXISTS spansh_request_tier_check,
	ADD CONSTRAINT spansh_request_tier_check CHECK (tier IN ('day', 'week', 'month')),
	-- How often a worker has started the request.
	ADD COLUMN attempts smallint NOT NULL DEFAULT 0,
	ADD COLUMN finished_at timestamptz,
	-- Why it failed, as a code. An error's text can name files and hosts.
	ADD COLUMN reason text CHECK (reason ~ '^[a-z_]{1,40}$');

-- Requests no longer expire, so what had expired must not run now.
UPDATE edda_galaxy.spansh_request SET requested_at = started_at
WHERE requested_at <= clock_timestamp() - interval '15 minutes'
	AND (started_at IS NULL OR requested_at > started_at);

-- A login that may ask for the other dumps may also ask for the first month.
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
		EXECUTE 'GRANT INSERT (tier) ON edda_galaxy.spansh_request TO ' || login;
	END LOOP;
END $$;
