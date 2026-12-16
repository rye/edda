-- Drops the tables that the typed `galaxy` schema replaces, and what exists only
-- for them. `migrate` never runs this: see edda-galaxy/src/drop_retained.rs.
--
-- Writers of the records take this lock before they touch the tables.
SELECT pg_advisory_xact_lock(3671360037);
-- Waiting for one table while holding another could deadlock with a reader of
-- both, and whoever comes after a waiting lock waits too. So each attempt takes
-- all tables or none. This first mode conflicts with vacuum but not with reads or
-- writes of rows, and makes autovacuum give way, which it does only for a lock
-- that waits.
LOCK TABLE edda_galaxy.entity, edda_galaxy.evidence, edda_galaxy.system_record_chunk,
	edda_galaxy.system_record_location, edda_galaxy.body_signal, edda_galaxy.body_value,
	edda_galaxy.body_footfall, edda_galaxy.body_organic, edda_galaxy.station_stock,
	edda_galaxy.backfill_cursor, edda_galaxy.backfill_toast_cursor
	IN SHARE UPDATE EXCLUSIVE MODE;
DO $$
DECLARE
	deadline timestamptz := clock_timestamp() + current_setting('lock_timeout')::interval;
BEGIN
	LOOP
		BEGIN
			LOCK TABLE edda_galaxy.entity, edda_galaxy.evidence, edda_galaxy.system_record_chunk,
				edda_galaxy.system_record_location, edda_galaxy.body_signal, edda_galaxy.body_value,
				edda_galaxy.body_footfall, edda_galaxy.body_organic, edda_galaxy.station_stock,
				edda_galaxy.backfill_cursor, edda_galaxy.backfill_toast_cursor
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
-- Migration 0064 drops these views, but it may not have run.
DROP VIEW IF EXISTS edda_galaxy.baseline_system, edda_galaxy.baseline_chunk;
-- Without CASCADE, something unknown that depends on a table stops this.
DROP TABLE edda_galaxy.entity, edda_galaxy.evidence, edda_galaxy.system_record_chunk,
	edda_galaxy.system_record_location, edda_galaxy.body_signal, edda_galaxy.body_value,
	edda_galaxy.body_footfall, edda_galaxy.body_organic, edda_galaxy.station_stock,
	edda_galaxy.backfill_cursor, edda_galaxy.backfill_toast_cursor;
