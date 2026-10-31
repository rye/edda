-- Owner: edda-ingestion. Explicit operator configuration; deliberately no defaults.
-- This is conservative admission accounting, not a PostgreSQL/filesystem quota.
CREATE TABLE edda_ingestion.resource_policy (
 singleton BOOLEAN PRIMARY KEY CHECK(singleton),revision BIGINT NOT NULL CHECK(revision>0),
 max_database_bytes BIGINT NOT NULL CHECK(max_database_bytes BETWEEN 1048576 AND 1099511627776),
 high_percent INTEGER NOT NULL CHECK(high_percent BETWEEN 2 AND 99),
 low_percent INTEGER NOT NULL CHECK(low_percent BETWEEN 1 AND 98 AND low_percent<high_percent),
 max_source_bytes BIGINT NOT NULL CHECK(max_source_bytes BETWEEN 1 AND 1099511627776),
 max_staging_bytes BIGINT NOT NULL CHECK(max_staging_bytes BETWEEN 1 AND 68719476736),
 min_free_bytes BIGINT NOT NULL CHECK(min_free_bytes BETWEEN 1 AND 1099511627776),
 wal_temp_backup_reserve_bytes BIGINT NOT NULL CHECK(wal_temp_backup_reserve_bytes BETWEEN 0 AND 1099511627776),
 database_growth_factor INTEGER NOT NULL CHECK(database_growth_factor BETWEEN 1 AND 128),
 max_acquisition_bytes BIGINT NOT NULL CHECK(max_acquisition_bytes BETWEEN 1 AND 67108864),
 max_reservations INTEGER NOT NULL CHECK(max_reservations BETWEEN 1 AND 2),
 observation_max_age_seconds INTEGER NOT NULL CHECK(observation_max_age_seconds BETWEEN 1 AND 300),
 max_tree_entries INTEGER NOT NULL CHECK(max_tree_entries BETWEEN 1 AND 100000),
 source_root TEXT NOT NULL CHECK(octet_length(source_root) BETWEEN 1 AND 4096),
 staging_root TEXT NOT NULL CHECK(octet_length(staging_root) BETWEEN 1 AND 4096),
 pg_data_directory TEXT NOT NULL CHECK(octet_length(pg_data_directory) BETWEEN 1 AND 4096),
 pg_system_identifier TEXT NOT NULL CHECK(pg_system_identifier~'^[0-9]{1,20}$'),
 volume_device TEXT NOT NULL CHECK(volume_device~'^[0-9]{1,20}$'),
 same_host_untunneled_unix_socket BOOLEAN NOT NULL CHECK(same_host_untunneled_unix_socket)
);
CREATE TABLE edda_ingestion.resource_observation (
 singleton BOOLEAN PRIMARY KEY CHECK(singleton),policy_revision BIGINT NOT NULL,
 observed_at TIMESTAMPTZ NOT NULL,pg_started_at TIMESTAMPTZ NOT NULL,
 filesystem_available_bytes BIGINT NOT NULL CHECK(filesystem_available_bytes>=0),
 source_used_bytes BIGINT NOT NULL CHECK(source_used_bytes>=0),staging_used_bytes BIGINT NOT NULL CHECK(staging_used_bytes>=0),
 valid BOOLEAN NOT NULL,pressure_latched BOOLEAN NOT NULL
);
CREATE TABLE edda_ingestion.resource_reservation (
 id UUID PRIMARY KEY,source_bytes BIGINT NOT NULL CHECK(source_bytes BETWEEN 1 AND 67108864),
 expires_at TIMESTAMPTZ NOT NULL,created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);

CREATE FUNCTION edda_ingestion.resource_admission(p_database_growth BIGINT,p_source_growth BIGINT,p_staging_growth BIGINT) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE p edda_ingestion.resource_policy%ROWTYPE;o edda_ingestion.resource_observation%ROWTYPE;
 db_bytes BIGINT;pending BIGINT;reserved BIGINT;source_bytes BIGINT;reason TEXT;age NUMERIC;high_bytes BIGINT;low_bytes BIGINT;
BEGIN
 IF p_database_growth IS NULL OR p_source_growth IS NULL OR p_staging_growth IS NULL OR p_database_growth NOT BETWEEN 0 AND 1099511627776 OR p_source_growth NOT BETWEEN 0 AND 1099511627776 OR p_staging_growth NOT BETWEEN 0 AND 1099511627776 THEN RAISE EXCEPTION 'invalid bounded resource request';END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8);
 SELECT * INTO p FROM edda_ingestion.resource_policy WHERE singleton;
 IF NOT FOUND THEN RETURN jsonb_build_object('allowed',false,'reason','resource_policy_unconfigured');END IF;
 SELECT * INTO o FROM edda_ingestion.resource_observation WHERE singleton;
 db_bytes:=pg_catalog.pg_database_size(pg_catalog.current_database());
 high_bytes:=p.max_database_bytes*p.high_percent/100;low_bytes:=p.max_database_bytes*p.low_percent/100;
 SELECT coalesce(sum(max_bytes),0)::bigint INTO pending FROM edda_ingestion.work WHERE state IN ('queued','waiting_for_source','retry_wait','leased') AND retry_deadline>clock_timestamp();
 SELECT coalesce(sum(r.source_bytes),0)::bigint INTO reserved FROM edda_ingestion.resource_reservation r;
 SELECT coalesce(sum(s.bytes),0)::bigint INTO source_bytes FROM edda_ingestion.source_reference s JOIN edda_ingestion.source_access a ON a.source_id=s.id WHERE a.state='available';
 age:=extract(epoch FROM(clock_timestamp()-o.observed_at));
 reason:=CASE
 WHEN o.singleton IS NULL OR NOT o.valid OR o.policy_revision<>p.revision THEN 'resource_observation_unknown'
 WHEN o.pg_started_at IS DISTINCT FROM pg_catalog.pg_postmaster_start_time() THEN 'resource_database_host_unverified'
 WHEN age<0 OR age>p.observation_max_age_seconds THEN 'resource_observation_stale'
 WHEN EXISTS(SELECT 1 FROM edda_ingestion.resource_reservation WHERE expires_at<=clock_timestamp()) THEN 'resource_reservation_expired'
 WHEN db_bytes+p_database_growth+(pending+reserved)*p.database_growth_factor>=high_bytes THEN 'resource_database_high'
 WHEN o.pressure_latched THEN 'resource_pressure_latched'
 WHEN greatest(o.source_used_bytes,source_bytes)+reserved+p_source_growth>p.max_source_bytes THEN 'resource_source_cap'
 WHEN o.staging_used_bytes+pending+reserved+p_staging_growth>p.max_staging_bytes THEN 'resource_staging_cap'
 WHEN o.filesystem_available_bytes < p.min_free_bytes+p.wal_temp_backup_reserve_bytes+p_database_growth+(pending+reserved)*p.database_growth_factor+reserved+p_source_growth+pending+reserved+p_staging_growth THEN 'resource_disk_headroom'
 ELSE 'resource_available' END;
 RETURN jsonb_build_object('allowed',reason='resource_available','reason',reason,'policy_revision',p.revision,
 'pressure_latched',o.pressure_latched,'database_bytes',db_bytes,'max_database_bytes',p.max_database_bytes,
 'high_database_bytes',high_bytes,'low_database_bytes',low_bytes,'target_to_low_bytes',greatest(0,db_bytes-low_bytes),
 'observation_age_seconds',age,'observation_max_age_seconds',p.observation_max_age_seconds,
 'filesystem_available_bytes',o.filesystem_available_bytes,'source_used_bytes',o.source_used_bytes,'staging_used_bytes',o.staging_used_bytes,
 'conservative_reserved_work_bytes',pending,'acquisition_reserved_bytes',reserved,'database_growth_factor',p.database_growth_factor,
 'max_source_bytes',p.max_source_bytes,'max_staging_bytes',p.max_staging_bytes,'min_free_bytes',p.min_free_bytes,
 'wal_temp_backup_reserve_bytes',p.wal_temp_backup_reserve_bytes,'measurement_scope',CASE WHEN o.valid AND o.policy_revision=p.revision AND age BETWEEN 0 AND p.observation_max_age_seconds AND o.pg_started_at=pg_catalog.pg_postmaster_start_time() THEN 'same_host_attested_single_volume' ELSE 'unknown_or_stale' END,
 'automatic_eviction',false,'filesystem_reclamation_estimate',NULL,'aggregate_rss_cpu_measured',false);
END $$;

CREATE FUNCTION edda_ingestion.reserve_resources(p_bytes BIGINT,p_seconds INTEGER) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE p edda_ingestion.resource_policy%ROWTYPE;r JSONB;token UUID;
BEGIN
 PERFORM pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8);
 SELECT * INTO p FROM edda_ingestion.resource_policy WHERE singleton;
 IF NOT FOUND THEN RETURN jsonb_build_object('allowed',false,'reason','resource_policy_unconfigured');END IF;
 IF p_bytes IS NULL OR p_seconds IS NULL OR p_bytes NOT BETWEEN 1 AND p.max_acquisition_bytes OR p_seconds NOT BETWEEN 1 AND 300 THEN RAISE EXCEPTION 'invalid bounded resource reservation';END IF;
 r:=edda_ingestion.resource_admission(p_bytes*p.database_growth_factor,p_bytes,p_bytes);
 IF r->'allowed'<>'true'::jsonb THEN RETURN r;END IF;
 IF (SELECT count(*) FROM edda_ingestion.resource_reservation)>=p.max_reservations THEN RETURN jsonb_build_object('allowed',false,'reason','resource_reservation_cap');END IF;
 token:=pg_catalog.gen_random_uuid();
 INSERT INTO edda_ingestion.resource_reservation(id,source_bytes,expires_at) VALUES(token,p_bytes,clock_timestamp()+p_seconds*interval '1 second');
 RETURN r||jsonb_build_object('reservation_id',token,'reserved_source_bytes',p_bytes,'reservation_seconds',p_seconds);
END $$;
CREATE FUNCTION edda_ingestion.release_resources(p_id UUID) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE removed INTEGER;
BEGIN
 PERFORM pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8);
 DELETE FROM edda_ingestion.resource_reservation WHERE id=p_id;GET DIAGNOSTICS removed=ROW_COUNT;
 -- Bytes may still exist. Releasing a commitment never certifies physical space.
 IF removed>0 THEN UPDATE edda_ingestion.resource_observation SET valid=false WHERE singleton;END IF;
 RETURN jsonb_build_object('released',removed=1,'fresh_observation_required',removed=1);
END $$;

CREATE FUNCTION edda_ingestion.validate_resource_reservation(p_id UUID) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE r JSONB;
BEGIN
 PERFORM pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8);
 IF NOT EXISTS(SELECT 1 FROM edda_ingestion.resource_reservation WHERE id=p_id AND expires_at>clock_timestamp()) THEN RETURN jsonb_build_object('allowed',false,'reason','resource_reservation_expired_or_unknown');END IF;
 r:=edda_ingestion.resource_admission(0,0,0);RETURN r;
END $$;

CREATE FUNCTION edda_ingestion.validate_resource_admission() RETURNS TRIGGER
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE r JSONB;factor INTEGER;
BEGIN
 -- Explicit trusted maintenance/migration SQL is not a service request path.
 IF edda_ingestion.import_operator() THEN RETURN NEW;END IF;
 IF TG_TABLE_NAME='source_reference' THEN
  IF EXISTS(SELECT 1 FROM edda_ingestion.source_reference WHERE id=NEW.id) THEN RETURN NEW;END IF;
  SELECT database_growth_factor INTO factor FROM edda_ingestion.resource_policy WHERE singleton;
  r:=edda_ingestion.resource_admission(NEW.bytes*coalesce(factor,1),NEW.bytes,0);
 ELSIF TG_OP='INSERT' THEN
  IF EXISTS(SELECT 1 FROM edda_ingestion.work WHERE id=NEW.id OR request_key=NEW.request_key) THEN RETURN NEW;END IF;
  SELECT database_growth_factor INTO factor FROM edda_ingestion.resource_policy WHERE singleton;
  r:=edda_ingestion.resource_admission(NEW.max_bytes*coalesce(factor,1),0,NEW.max_bytes);
 ELSIF NEW.state='leased' AND OLD.state<>'leased' THEN
  r:=edda_ingestion.resource_admission(0,0,0);
 ELSE RETURN NEW;END IF;
 IF r->'allowed' IS DISTINCT FROM 'true'::jsonb THEN RAISE EXCEPTION 'resource admission refused: %',r->>'reason';END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER zz_resource_source_admission BEFORE INSERT ON edda_ingestion.source_reference FOR EACH ROW EXECUTE FUNCTION edda_ingestion.validate_resource_admission();
CREATE TRIGGER zz_resource_work_admission BEFORE INSERT OR UPDATE ON edda_ingestion.work FOR EACH ROW EXECUTE FUNCTION edda_ingestion.validate_resource_admission();
REVOKE ALL ON edda_ingestion.resource_policy,edda_ingestion.resource_observation,edda_ingestion.resource_reservation FROM PUBLIC;
REVOKE ALL ON FUNCTION edda_ingestion.resource_admission(BIGINT,BIGINT,BIGINT),edda_ingestion.reserve_resources(BIGINT,INTEGER),edda_ingestion.release_resources(UUID),edda_ingestion.validate_resource_reservation(UUID),edda_ingestion.validate_resource_admission() FROM PUBLIC;
