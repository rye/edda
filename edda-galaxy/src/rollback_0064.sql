-- Undo migration 0064, whether it is complete or stopped halfway. Run with
-- psql -v ON_ERROR_STOP=1. Reads and writes continue while the index builds.
-- If this fails, run it again: it replaces whatever an earlier run left.
-- A shorter limit would cancel the index build on every run.
SET statement_timeout = 0;
SET lock_timeout = 0;
DROP INDEX CONCURRENTLY IF EXISTS edda_galaxy.galaxy_system_xy;
CREATE INDEX CONCURRENTLY galaxy_system_xy ON edda_galaxy.entity USING gist
 (point((data->'coords'->>0)::float8,(data->'coords'->>1)::float8))
 WHERE world='live' AND kind='system' AND data ? 'coords';
-- The rest restores the views and privileges of migration 0059.
BEGIN;
SET LOCAL lock_timeout = '2s';
CREATE OR REPLACE VIEW edda_galaxy.baseline_chunk AS
	SELECT hash, payload, raw_bytes, raw_system_bytes, entries, refs
	FROM edda_galaxy.system_record_chunk;
CREATE OR REPLACE VIEW edda_galaxy.baseline_system AS
	SELECT address, chunk, ordinal, source_digest, source_batch
	FROM edda_galaxy.system_record_location;
REVOKE ALL ON edda_galaxy.baseline_chunk, edda_galaxy.baseline_system FROM PUBLIC;
-- The role that migrates may not own the tables.
DO $$
DECLARE
	item record;
BEGIN
	FOR item IN
		SELECT v.name AS view_name, r.rolname
		FROM (VALUES
			('baseline_chunk', 'edda_galaxy.system_record_chunk'::regclass),
			('baseline_system', 'edda_galaxy.system_record_location'::regclass)
		) AS v(name, relation)
		JOIN pg_class c ON c.oid = v.relation
		JOIN pg_roles r ON r.oid = c.relowner
	LOOP
		EXECUTE format('ALTER VIEW edda_galaxy.%I OWNER TO %I', item.view_name, item.rolname);
	END LOOP;
END $$;
-- A view has its own privileges. Repeat the data privileges each role holds on
-- the table, which include SELECT for the bound public_reader.
DO $$
DECLARE
	item record;
BEGIN
	FOR item IN
		SELECT v.name AS view_name, a.privilege_type, r.rolname
		FROM (VALUES
			('baseline_chunk', 'edda_galaxy.system_record_chunk'::regclass),
			('baseline_system', 'edda_galaxy.system_record_location'::regclass)
		) AS v(name, relation)
		JOIN pg_class c ON c.oid = v.relation
		CROSS JOIN LATERAL aclexplode(c.relacl) AS a
		JOIN pg_roles r ON r.oid = a.grantee
		WHERE a.grantee <> c.relowner
			AND a.privilege_type IN ('SELECT', 'INSERT', 'UPDATE', 'DELETE')
	LOOP
		EXECUTE format('GRANT %s ON edda_galaxy.%I TO %I',
			item.privilege_type, item.view_name, item.rolname);
	END LOOP;
END $$;
DELETE FROM edda_galaxy.migration WHERE version = 64;
COMMIT;
