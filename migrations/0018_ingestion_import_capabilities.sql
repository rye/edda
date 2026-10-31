-- Owner: edda-ingestion. Closed lease capabilities for the catalog owner.
CREATE FUNCTION edda_ingestion.catalog_import_claim(p_job TEXT,p_fence BIGINT,p_worker TEXT,p_source TEXT) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' SET TimeZone='UTC' AS $$
DECLARE w edda_ingestion.work%ROWTYPE;s edda_ingestion.source_reference%ROWTYPE;
BEGIN
 IF p_job IS NULL OR length(p_job)>64 OR p_fence IS NULL OR p_fence<1 OR p_worker IS NULL OR p_worker!~'^[A-Za-z0-9_.-]{1,128}$' OR p_source IS NULL OR p_source!~'^[a-fA-F0-9]{64}$' THEN RAISE EXCEPTION 'invalid bounded import lease';END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8);
 SELECT * INTO STRICT w FROM edda_ingestion.work WHERE id=p_job FOR UPDATE;
 IF w.state<>'leased' OR w.fence<>p_fence OR w.worker_id IS DISTINCT FROM p_worker OR w.source_id IS DISTINCT FROM p_source OR w.lease_until<=clock_timestamp() OR w.retry_deadline<=clock_timestamp() THEN RAISE EXCEPTION 'import lease is stale or expired';END IF;
 SELECT * INTO STRICT s FROM edda_ingestion.source_reference WHERE id=p_source;
 IF cardinality(w.systems) NOT BETWEEN 1 AND 64 OR cardinality(s.systems) NOT BETWEEN 1 AND 64 OR EXISTS(SELECT 1 FROM unnest(w.systems||s.systems) a WHERE a IS NULL OR a NOT BETWEEN 0 AND 18446744073709551615)
 OR s.bytes NOT BETWEEN 1 AND 67108864 OR s.bodies NOT BETWEEN 0 AND 100000 OR s.bytes>w.max_bytes OR s.bodies>w.max_bodies OR w.max_bytes NOT BETWEEN 1 AND 67108864 OR w.max_bodies NOT BETWEEN 1 AND 100000 OR NOT(w.systems<@s.systems) OR s.normalizer_revision<w.required_revision
 OR NOT EXISTS(SELECT 1 FROM edda_ingestion.source_access WHERE source_id=p_source AND state='available')
 OR EXISTS(SELECT 1 FROM unnest(w.systems) a WHERE NOT EXISTS(SELECT 1 FROM edda_ingestion.source_scope c WHERE c.source_id=s.id AND c.system_address=a AND c.tier=w.tier AND (w.required_observed_after IS NULL OR (c.unknown_times=0 AND c.earliest_observed_at>=w.required_observed_after))))
 OR NOT EXISTS(SELECT 1 FROM edda_ingestion.attempt WHERE job_id=w.id AND fence=w.fence AND source_id=s.id AND worker_id=p_worker AND state='running')
 THEN RAISE EXCEPTION 'source does not satisfy frozen import scope and budgets';END IF;
 RETURN jsonb_build_object('job_id',w.id,'fence',w.fence,'worker_id',p_worker,'source_id',s.id,
 'systems',to_jsonb(w.systems::text[]),'tier',w.tier,'max_bytes',w.max_bytes,'max_bodies',w.max_bodies,
 'required_generation',w.required_generation,'required_revision',w.required_revision,'required_observed_after',w.required_observed_after::text,
 'lease_until',w.lease_until::text,'retry_deadline',w.retry_deadline::text,
 'source_systems',to_jsonb(s.systems::text[]),'source_bytes',s.bytes,'source_bodies',s.bodies,
 'provider',s.provider,'manifest_sha256',s.manifest_sha256,'output_sha256',s.output_sha256,'upstream_sha256',s.upstream_sha256,'normalizer_revision',s.normalizer_revision);
END $$;

CREATE FUNCTION edda_ingestion.catalog_import_commit(p_claim JSONB,p_receipt JSONB) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' SET TimeZone='UTC' AS $$
DECLARE w edda_ingestion.work%ROWTYPE;s edda_ingestion.source_reference%ROWTYPE;
BEGIN
 IF p_claim IS NULL OR p_receipt IS NULL OR pg_column_size(p_claim)>32768 OR pg_column_size(p_receipt)>16384 THEN RAISE EXCEPTION 'invalid final import proof';END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8);
 SELECT * INTO STRICT w FROM edda_ingestion.work WHERE id=p_claim->>'job_id' FOR UPDATE;
 SELECT * INTO STRICT s FROM edda_ingestion.source_reference WHERE id=p_claim->>'source_id';
 IF w.state<>'complete' OR w.fence IS DISTINCT FROM (p_claim->>'fence')::bigint OR w.source_id IS DISTINCT FROM s.id OR w.receipt IS DISTINCT FROM p_receipt
 OR to_jsonb(w.systems::text[]) IS DISTINCT FROM p_claim->'systems' OR w.tier IS DISTINCT FROM p_claim->>'tier'
 OR w.max_bytes IS DISTINCT FROM (p_claim->>'max_bytes')::bigint OR w.max_bodies IS DISTINCT FROM (p_claim->>'max_bodies')::bigint
 OR w.required_generation IS DISTINCT FROM (p_claim->>'required_generation')::bigint OR w.required_revision IS DISTINCT FROM (p_claim->>'required_revision')::integer
 OR w.required_observed_after IS DISTINCT FROM (p_claim->>'required_observed_after')::timestamptz
 OR w.retry_deadline IS DISTINCT FROM (p_claim->>'retry_deadline')::timestamptz
 OR clock_timestamp()>=(p_claim->>'lease_until')::timestamptz OR clock_timestamp()>=w.retry_deadline
 OR s.manifest_sha256 IS DISTINCT FROM p_claim->>'manifest_sha256' OR s.output_sha256 IS DISTINCT FROM p_claim->>'output_sha256'
 OR s.bytes IS DISTINCT FROM (p_claim->>'source_bytes')::bigint OR s.bodies IS DISTINCT FROM (p_claim->>'source_bodies')::bigint
 OR to_jsonb(s.systems::text[]) IS DISTINCT FROM p_claim->'source_systems'
 OR NOT EXISTS(SELECT 1 FROM edda_ingestion.source_access WHERE source_id=s.id AND state='available')
 OR NOT EXISTS(SELECT 1 FROM edda_ingestion.attempt WHERE job_id=w.id AND fence=w.fence AND source_id=s.id AND worker_id=p_claim->>'worker_id' AND state='complete' AND checkpoint=p_receipt)
 THEN RAISE EXCEPTION 'final import checkpoint/fence/source/deadline changed';END IF;
END $$;

-- These triggers close direct staging-DML bypasses. Migration/operator sessions
-- remain explicit trusted administrators; service logins receive no bypass.
CREATE FUNCTION edda_ingestion.import_operator() RETURNS BOOLEAN
LANGUAGE sql STABLE SET search_path=pg_catalog,pg_temp AS $$
 SELECT pg_has_role(session_user,'pg_database_owner','MEMBER') OR coalesce((SELECT rolsuper FROM pg_roles WHERE rolname=session_user),false)
$$;
CREATE FUNCTION edda_ingestion.validate_runtime_source() RETURNS TRIGGER
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
BEGIN
 IF edda_ingestion.import_operator() THEN RETURN NEW;END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8);
 IF TG_TABLE_NAME='source_reference' THEN
  IF TG_OP<>'INSERT' THEN RAISE EXCEPTION 'verified source reference is immutable';END IF;
  IF NEW.id!~'^[a-fA-F0-9]{64}$' OR NEW.manifest_sha256!~'^[a-fA-F0-9]{64}$' OR NEW.output_sha256!~'^[a-fA-F0-9]{64}$' OR NEW.upstream_sha256!~'^[a-fA-F0-9]{64}$'
  OR jsonb_typeof(NEW.manifest)<>'object' OR octet_length(NEW.manifest::text)>1048576
  OR NOT(NEW.manifest ?& ARRAY['source','source_sha256','output_sha256','format_version','source_scan_complete','coverage','systems_selected','bodies_selected'])
  OR jsonb_typeof(NEW.manifest->'source') IS DISTINCT FROM 'string' OR jsonb_typeof(NEW.manifest->'source_sha256') IS DISTINCT FROM 'string' OR jsonb_typeof(NEW.manifest->'output_sha256') IS DISTINCT FROM 'string'
  OR (NEW.manifest->'format_version')::text NOT IN ('1','2')
  OR jsonb_typeof(NEW.manifest->'systems_selected') IS DISTINCT FROM 'number' OR (NEW.manifest->'systems_selected')::text!~'^[0-9]{1,3}$'
  OR jsonb_typeof(NEW.manifest->'bodies_selected') IS DISTINCT FROM 'number' OR (NEW.manifest->'bodies_selected')::text!~'^[0-9]{1,6}$'
  OR (NEW.manifest ? 'normalizer_revision' AND (jsonb_typeof(NEW.manifest->'normalizer_revision')<>'number' OR (NEW.manifest->'normalizer_revision')::text!~'^[0-9]{1,5}$'))
  OR coalesce(array_ndims(NEW.systems),1)<>1
  OR abs(extract(epoch FROM (NEW.created_at-clock_timestamp())))>1
  OR NEW.manifest->>'source' IS DISTINCT FROM NEW.provider OR NEW.manifest->>'output_sha256' IS DISTINCT FROM NEW.output_sha256 OR NEW.manifest->>'source_sha256' IS DISTINCT FROM NEW.upstream_sha256
  OR coalesce((NEW.manifest->>'normalizer_revision')::integer,(NEW.manifest->>'format_version')::integer) IS DISTINCT FROM NEW.normalizer_revision
  OR (NEW.manifest->>'systems_selected')::bigint IS DISTINCT FROM cardinality(NEW.systems) OR (NEW.manifest->>'bodies_selected')::bigint IS DISTINCT FROM NEW.bodies
  OR NEW.manifest->'source_scan_complete' IS DISTINCT FROM 'true'::jsonb OR NEW.manifest->'coverage'->>'status' IS DISTINCT FROM 'partial'
  OR NEW.id IS DISTINCT FROM encode(sha256(convert_to(NEW.manifest_sha256||':'||(NEW.manifest->'output_sha256')::text,'UTF8')),'hex')
  OR EXISTS(SELECT 1 FROM unnest(NEW.systems) a WHERE a IS NULL OR a NOT BETWEEN 0 AND 18446744073709551615)
  OR (SELECT count(DISTINCT a) FROM unnest(NEW.systems) a)<>cardinality(NEW.systems)
  THEN RAISE EXCEPTION 'invalid bounded immutable source reference';END IF;
  -- ON CONFLICT retry remains inert at capacity; only a new identity reserves.
  IF NOT EXISTS(SELECT 1 FROM edda_ingestion.source_reference WHERE id=NEW.id) AND ((SELECT count(*) FROM edda_ingestion.source_reference)>=4096 OR (SELECT coalesce(sum(bytes),0) FROM edda_ingestion.source_reference)+NEW.bytes>4294967296) THEN RAISE EXCEPTION 'source registry row/byte capacity reached';END IF;
 ELSIF TG_TABLE_NAME='source_scope' THEN
  IF TG_OP<>'INSERT' THEN RAISE EXCEPTION 'verified source scope is immutable';END IF;
  IF NOT EXISTS(SELECT 1 FROM edda_ingestion.source_reference s WHERE s.id=NEW.source_id AND NEW.system_address=ANY(s.systems)
   AND NEW.unknown_times<=greatest(1,s.bodies) AND coalesce(s.manifest->'projection_families','["system","body"]'::jsonb) ? CASE WHEN NEW.tier='system_coordinates' THEN 'system' ELSE 'body' END)
  THEN RAISE EXCEPTION 'source capability is outside verified bounded scope';END IF;
 ELSE
  IF TG_OP='UPDATE' AND NEW.source_id IS DISTINCT FROM OLD.source_id THEN RAISE EXCEPTION 'source access identity is immutable';END IF;
  IF NEW.directory IS NOT NULL AND (NEW.directory!~'^/' OR octet_length(NEW.directory)>4096 OR NEW.directory~'[[:cntrl:]]') THEN RAISE EXCEPTION 'invalid bounded local source path';END IF;
  IF TG_OP='UPDATE' AND (NEW.directory,NEW.state) IS DISTINCT FROM (OLD.directory,OLD.state)
   AND EXISTS(SELECT 1 FROM edda_ingestion.work WHERE source_id=OLD.source_id AND state='leased' AND lease_until>clock_timestamp())
  THEN RAISE EXCEPTION 'source is protected by an active lease';END IF;
 END IF;RETURN NEW;
END $$;
CREATE TRIGGER validate_runtime_source BEFORE INSERT OR UPDATE ON edda_ingestion.source_reference FOR EACH ROW EXECUTE FUNCTION edda_ingestion.validate_runtime_source();
CREATE TRIGGER validate_runtime_scope BEFORE INSERT OR UPDATE ON edda_ingestion.source_scope FOR EACH ROW EXECUTE FUNCTION edda_ingestion.validate_runtime_source();
CREATE TRIGGER validate_runtime_access BEFORE INSERT OR UPDATE ON edda_ingestion.source_access FOR EACH ROW EXECUTE FUNCTION edda_ingestion.validate_runtime_source();

CREATE FUNCTION edda_ingestion.validate_runtime_work() RETURNS TRIGGER
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE v_stronger BOOLEAN:=false;v_refresh BOOLEAN:=false;v_revive BOOLEAN:=false;v_start BOOLEAN:=false;v_recovery BOOLEAN:=false;
BEGIN
 IF edda_ingestion.import_operator() THEN RETURN NEW;END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8);
 IF (NEW.state<>'complete' AND NEW.receipt IS NOT NULL) OR octet_length(NEW.receipt::text)>16384 THEN RAISE EXCEPTION 'only a bounded completed receipt may be retained';END IF;
 IF NEW.id='' OR length(NEW.id)>64 OR NEW.request_key IS DISTINCT FROM edda_ingestion.work_key(NEW.systems::text[],NEW.tier)
 OR coalesce(array_ndims(NEW.systems),1)<>1 OR coalesce(array_ndims(NEW.reasons),1)<>1
 OR EXISTS(SELECT 1 FROM unnest(NEW.systems) a WHERE a IS NULL OR a NOT BETWEEN 0 AND 18446744073709551615)
 OR (SELECT count(DISTINCT a) FROM unnest(NEW.systems) a)<>cardinality(NEW.systems)
 OR NEW.policy_version!~'^[A-Za-z0-9_.-]{1,128}$' OR EXISTS(SELECT 1 FROM unnest(NEW.reasons) v WHERE v IS NULL OR v!~'^[A-Za-z0-9_.-]{1,64}$')
 OR (NEW.worker_id IS NOT NULL AND NEW.worker_id!~'^[A-Za-z0-9_.-]{1,128}$') OR NEW.retry_deadline>clock_timestamp()+interval '1 day'
 OR NEW.last_error IS NOT NULL AND NEW.last_error!~'^[A-Za-z0-9_.-]{1,128}$'
 THEN RAISE EXCEPTION 'invalid bounded work metadata';END IF;
 IF TG_OP='INSERT' THEN
  IF (SELECT count(*) FROM edda_ingestion.work)>=8192 THEN RAISE EXCEPTION 'work history capacity reached';END IF;
  IF NEW.state NOT IN ('queued','waiting_for_source') OR NEW.attempts<>0 OR NEW.fence<>0 OR NEW.source_id IS NOT NULL OR NEW.receipt IS NOT NULL OR abs(extract(epoch FROM (NEW.created_at-clock_timestamp())))>1 THEN RAISE EXCEPTION 'new work must start without a lease or receipt';END IF;
 ELSE
  IF (NEW.id,NEW.request_key,NEW.systems,NEW.tier,NEW.created_at) IS DISTINCT FROM (OLD.id,OLD.request_key,OLD.systems,OLD.tier,OLD.created_at) THEN RAISE EXCEPTION 'work identity and scope are immutable';END IF;
  IF NEW.required_generation<OLD.required_generation OR NEW.required_revision<OLD.required_revision OR (OLD.required_observed_after IS NOT NULL AND (NEW.required_observed_after IS NULL OR NEW.required_observed_after<OLD.required_observed_after)) OR NEW.max_bytes>OLD.max_bytes OR NEW.max_bodies>OLD.max_bodies OR NEW.max_attempts>OLD.max_attempts THEN RAISE EXCEPTION 'work requirements cannot be relaxed';END IF;
  v_stronger:=NEW.required_generation>OLD.required_generation OR NEW.required_revision>OLD.required_revision OR NEW.required_observed_after>OLD.required_observed_after OR (OLD.required_observed_after IS NULL AND NEW.required_observed_after IS NOT NULL) OR NEW.max_bytes<OLD.max_bytes OR NEW.max_bodies<OLD.max_bodies OR NEW.max_attempts<OLD.max_attempts OR NEW.policy_version<>OLD.policy_version OR (OLD.interest_managed AND OLD.last_error='interest_expired' AND NOT NEW.interest_managed);
  v_stronger:=coalesce(v_stronger,false);
  v_start:=NEW.state='leased' AND OLD.state<>'leased';
  IF NEW.source_id IS DISTINCT FROM OLD.source_id AND NOT v_start THEN RAISE EXCEPTION 'source identity changes only when acquiring a new lease';END IF;
  v_refresh:=OLD.state='complete' AND NEW.state='queued' AND EXISTS(SELECT 1 FROM edda_ingestion.work_interest WHERE job_id=OLD.id AND expires_at>clock_timestamp()) AND EXISTS(SELECT 1 FROM edda_ingestion.source_reference s JOIN edda_ingestion.source_access a ON a.source_id=s.id WHERE a.state='available' AND s.id<>OLD.source_id AND OLD.systems<@s.systems AND s.bytes<=NEW.max_bytes AND s.bodies<=NEW.max_bodies AND s.normalizer_revision>=NEW.required_revision);
  v_revive:=OLD.last_error='interest_expired' AND NEW.state='queued' AND EXISTS(SELECT 1 FROM edda_ingestion.work_interest WHERE job_id=OLD.id AND expires_at>clock_timestamp());
  v_recovery:=NEW.state<>'leased' AND ((OLD.state='leased' AND OLD.lease_until<=clock_timestamp()) OR (NEW.last_error='source_missing' AND NOT EXISTS(SELECT 1 FROM edda_ingestion.source_access WHERE source_id=OLD.source_id AND state='available')));
  IF OLD.state='leased' AND NEW.state='leased' AND (NEW.fence,NEW.worker_id,NEW.lease_until,NEW.source_id,NEW.attempts,NEW.max_bytes,NEW.max_bodies,NEW.required_generation,NEW.required_revision,NEW.required_observed_after,NEW.policy_version) IS DISTINCT FROM (OLD.fence,OLD.worker_id,OLD.lease_until,OLD.source_id,OLD.attempts,OLD.max_bytes,OLD.max_bodies,OLD.required_generation,OLD.required_revision,OLD.required_observed_after,OLD.policy_version) THEN RAISE EXCEPTION 'active lease is frozen';END IF;
  IF v_start THEN
   IF OLD.state NOT IN ('queued','retry_wait','waiting_for_source') OR NEW.fence<>OLD.fence+1 OR NEW.attempts<>OLD.attempts+1 OR OLD.retry_deadline<=clock_timestamp() OR OLD.attempts>=OLD.max_attempts THEN RAISE EXCEPTION 'invalid fenced lease transition';END IF;
  ELSIF v_stronger OR v_refresh THEN
   IF NEW.state<>'queued' OR NEW.fence<>OLD.fence+1 OR NEW.attempts<>0 OR NEW.receipt IS NOT NULL OR (SELECT count(*) FROM edda_ingestion.attempt WHERE job_id=OLD.id)>=128 THEN RAISE EXCEPTION 'invalid bounded requirement reopen';END IF;
  ELSIF v_revive THEN
   IF NEW.fence<>OLD.fence OR NEW.attempts<>0 THEN RAISE EXCEPTION 'invalid transient interest revival';END IF;
  ELSE
   IF NEW.fence<>OLD.fence+(CASE WHEN v_recovery THEN 1 ELSE 0 END) OR NEW.attempts<>OLD.attempts OR (NEW.retry_deadline IS DISTINCT FROM OLD.retry_deadline) THEN RAISE EXCEPTION 'work fence/attempt/deadline cannot be rewritten';END IF;
   IF OLD.state IN ('complete','failed') AND NEW.state<>OLD.state THEN RAISE EXCEPTION 'completed/failed work needs a new requirement';END IF;
  END IF;
 END IF;
 IF NEW.state='leased' THEN
  IF NEW.lease_until<=clock_timestamp() OR NEW.lease_until>least(NEW.retry_deadline,clock_timestamp()+interval '300 seconds')
  OR (SELECT count(*) FROM edda_ingestion.work WHERE id<>NEW.id AND state='leased' AND lease_until>clock_timestamp())>=2
  OR (SELECT count(*) FROM edda_ingestion.attempt WHERE job_id=NEW.id)>=128
  OR NOT EXISTS(SELECT 1 FROM edda_ingestion.source_reference s JOIN edda_ingestion.source_access a ON a.source_id=s.id WHERE s.id=NEW.source_id AND a.state='available' AND NEW.systems<@s.systems AND s.bytes<=NEW.max_bytes AND s.bodies<=NEW.max_bodies AND s.normalizer_revision>=NEW.required_revision
    AND NOT EXISTS(SELECT 1 FROM unnest(NEW.systems) address WHERE NOT EXISTS(SELECT 1 FROM edda_ingestion.source_scope c WHERE c.source_id=s.id AND c.system_address=address AND c.tier=NEW.tier AND (NEW.required_observed_after IS NULL OR (c.unknown_times=0 AND c.earliest_observed_at>=NEW.required_observed_after)))))
  THEN RAISE EXCEPTION 'lease exceeds bounded capacity or source capability';END IF;
 END IF;
 IF NEW.state='complete' AND (TG_OP='INSERT' OR OLD.state<>'complete' OR NEW.receipt IS DISTINCT FROM OLD.receipt) THEN
  IF TG_OP<>'UPDATE' OR OLD.state<>'leased' OR NEW.source_id IS DISTINCT FROM OLD.source_id OR NEW.fence<>OLD.fence OR NOT edda_catalog.import_completion_ready(NEW.id,NEW.fence,NEW.source_id,NEW.receipt) THEN RAISE EXCEPTION 'complete work requires its finished catalog import session';END IF;
 END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER validate_runtime_work BEFORE INSERT OR UPDATE ON edda_ingestion.work FOR EACH ROW EXECUTE FUNCTION edda_ingestion.validate_runtime_work();

CREATE FUNCTION edda_ingestion.validate_runtime_attempt() RETURNS TRIGGER
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE w edda_ingestion.work%ROWTYPE;
BEGIN
 IF edda_ingestion.import_operator() THEN RETURN NEW;END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8);SELECT * INTO STRICT w FROM edda_ingestion.work WHERE id=NEW.job_id;
 IF octet_length(NEW.checkpoint::text)>16384 OR (NEW.error_code IS NOT NULL AND NEW.error_code!~'^[A-Za-z0-9_.-]{1,128}$') THEN RAISE EXCEPTION 'invalid bounded attempt checkpoint/error';END IF;
 IF TG_OP='INSERT' THEN
  IF (SELECT count(*) FROM edda_ingestion.attempt WHERE job_id=NEW.job_id)>=128 OR NEW.fence<>w.fence OR NEW.source_id IS DISTINCT FROM w.source_id OR NEW.worker_id IS DISTINCT FROM w.worker_id OR w.state<>'leased' OR NEW.state<>'running' OR NEW.checkpoint IS NOT NULL OR NEW.finished_at IS NOT NULL OR abs(extract(epoch FROM (NEW.started_at-clock_timestamp())))>1 THEN RAISE EXCEPTION 'attempt must match current bounded lease';END IF;
 ELSE
  IF (NEW.job_id,NEW.fence,NEW.source_id,NEW.worker_id,NEW.started_at) IS DISTINCT FROM (OLD.job_id,OLD.fence,OLD.source_id,OLD.worker_id,OLD.started_at) OR OLD.state<>'running' OR NEW.state='running' OR NEW.finished_at IS NULL OR abs(extract(epoch FROM (NEW.finished_at-clock_timestamp())))>1 THEN RAISE EXCEPTION 'attempt history is immutable after completion';END IF;
  IF NEW.state='complete' AND (w.state<>'complete' OR w.fence<>NEW.fence OR w.source_id IS DISTINCT FROM NEW.source_id OR w.receipt IS DISTINCT FROM NEW.checkpoint OR NOT edda_catalog.import_completion_ready(w.id,w.fence,w.source_id,NEW.checkpoint)) THEN RAISE EXCEPTION 'attempt checkpoint requires matching catalog publication';END IF;
  IF NEW.state<>'complete' AND NEW.checkpoint IS NOT NULL THEN RAISE EXCEPTION 'failed attempt cannot claim a catalog checkpoint';END IF;
 END IF;RETURN NEW;
END $$;
CREATE TRIGGER validate_runtime_attempt BEFORE INSERT OR UPDATE ON edda_ingestion.attempt FOR EACH ROW EXECUTE FUNCTION edda_ingestion.validate_runtime_attempt();
REVOKE ALL ON ALL FUNCTIONS IN SCHEMA edda_ingestion FROM PUBLIC;
