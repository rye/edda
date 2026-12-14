-- Name the retained system record tables for what they hold. Only catalog names
-- change: no heap, TOAST or index page is rewritten. The table privileges,
-- storage options and OIDs are kept.

-- Keep recorded timings in the same series as new ones. The phase is part of the
-- primary key. A process writes only one spelling, but if both exist the old
-- row keeps its name until the retention window removes it.
LOCK TABLE edda_galaxy.write_timing IN SHARE ROW EXCLUSIVE MODE;
UPDATE edda_galaxy.write_timing AS old
SET phase = names.renamed
FROM (VALUES
	('baseline_chunk', 'record_chunk'),
	('baseline_system', 'record_location'),
	('baseline_maintenance', 'record_maintenance'),
	('baseline_rebuild_partial', 'record_rebuild_partial'),
	('baseline_rebuild_full', 'record_rebuild_full')
) AS names(previous, renamed)
WHERE old.phase = names.previous
	AND NOT EXISTS (
		SELECT FROM edda_galaxy.write_timing AS new
		WHERE new.window_start = old.window_start AND new.process = old.process
			AND new.source_kind = old.source_kind AND new.phase = names.renamed
	);

-- Writers take the record write lock before they touch either table, so wait
-- for that lock first. Readers do not take it and join the tables in either
-- order, so waiting for one table while holding the other could deadlock.
-- NOWAIT never does: each attempt takes both tables or releases both.
SELECT pg_advisory_xact_lock(3671360037);
-- PostgreSQL cancels autovacuum only for a session that waits for its lock,
-- which NOWAIT never does. This mode conflicts with vacuum but not with reads
-- or row writes, so nothing queues behind the wait.
LOCK TABLE edda_galaxy.baseline_chunk, edda_galaxy.baseline_system
	IN SHARE UPDATE EXCLUSIVE MODE;
DO $$
DECLARE
	deadline timestamptz := clock_timestamp() + current_setting('lock_timeout')::interval;
BEGIN
	LOOP
		BEGIN
			LOCK TABLE edda_galaxy.baseline_chunk, edda_galaxy.baseline_system
				IN ACCESS EXCLUSIVE MODE NOWAIT;
			EXIT;
		EXCEPTION WHEN lock_not_available THEN
			IF clock_timestamp() >= deadline THEN
				RAISE;
			END IF;
		END;
		PERFORM pg_sleep(0.01);
	END LOOP;
END $$;

ALTER TABLE edda_galaxy.baseline_chunk RENAME TO system_record_chunk;
ALTER TABLE edda_galaxy.baseline_system RENAME TO system_record_location;
ALTER INDEX edda_galaxy.galaxy_baseline_fragmented RENAME TO galaxy_system_record_chunk_fragmented;
ALTER INDEX edda_galaxy.galaxy_baseline_unused RENAME TO galaxy_system_record_chunk_unused;
-- Online migration 0046 may not have run yet, or may have left an invalid index.
ALTER INDEX IF EXISTS edda_galaxy.galaxy_baseline_system_chunk RENAME TO galaxy_system_record_location_chunk;

-- Constraint names come from the old table names. The primary key indexes follow
-- their constraints. PostgreSQL 18 also names NOT NULL constraints, so the set
-- depends on the server version.
DO $$
DECLARE
	item record;
BEGIN
	FOR item IN
		SELECT c.relname, t.conname,
			CASE c.relname
				WHEN 'system_record_chunk' THEN regexp_replace(t.conname, '^baseline_chunk_', 'system_record_chunk_')
				ELSE regexp_replace(t.conname, '^baseline_system_', 'system_record_location_')
			END AS renamed
		FROM pg_constraint t
		JOIN pg_class c ON c.oid = t.conrelid
		WHERE c.oid IN (
			'edda_galaxy.system_record_chunk'::regclass,
			'edda_galaxy.system_record_location'::regclass
		)
		ORDER BY c.relname, t.conname
	LOOP
		IF item.renamed <> item.conname THEN
			EXECUTE format('ALTER TABLE edda_galaxy.%I RENAME CONSTRAINT %I TO %I',
				item.relname, item.conname, item.renamed);
		END IF;
	END LOOP;
END $$;

-- Processes started before this migration keep using the old names until they
-- restart. Both views are automatically updatable. Migration 0064 drops them.
CREATE VIEW edda_galaxy.baseline_chunk AS
	SELECT hash, payload, raw_bytes, raw_system_bytes, entries, refs
	FROM edda_galaxy.system_record_chunk;
CREATE VIEW edda_galaxy.baseline_system AS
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
