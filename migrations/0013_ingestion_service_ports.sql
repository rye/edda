-- Owner: edda-ingestion. Closed cross-owner capabilities for cache intent.
CREATE FUNCTION edda_ingestion.work_key(p_systems TEXT[],p_tier TEXT) RETURNS TEXT
LANGUAGE sql IMMUTABLE STRICT SET search_path=pg_catalog,pg_temp AS $$
 SELECT encode(sha256(convert_to('work-v2:'||p_tier||':'||coalesce(string_agg(v::text,',' ORDER BY v),''),'UTF8')),'hex')
 FROM (SELECT DISTINCT x::numeric AS v FROM unnest(p_systems) x) normalized
$$;
UPDATE edda_ingestion.work SET request_key=edda_ingestion.work_key(systems::text[],tier);

CREATE FUNCTION edda_ingestion.choose_source(p_job TEXT) RETURNS TEXT LANGUAGE sql VOLATILE SECURITY DEFINER
SET search_path=pg_catalog,pg_temp AS $$
 SELECT s.id FROM edda_ingestion.source_reference s JOIN edda_ingestion.source_access a ON a.source_id=s.id CROSS JOIN edda_ingestion.work w
 WHERE w.id=p_job AND a.state='available' AND w.systems <@ s.systems AND s.bytes<=w.max_bytes AND s.bodies<=w.max_bodies AND s.normalizer_revision>=w.required_revision
 AND NOT EXISTS(SELECT 1 FROM unnest(w.systems) address WHERE NOT EXISTS(SELECT 1 FROM edda_ingestion.source_scope c WHERE c.source_id=s.id AND c.system_address=address AND c.tier=w.tier AND (w.required_observed_after IS NULL OR (c.unknown_times=0 AND c.earliest_observed_at>=w.required_observed_after))))
 ORDER BY s.normalizer_revision DESC,s.created_at DESC,s.id LIMIT 1
$$;
CREATE FUNCTION edda_ingestion.refresh_work_interests() RETURNS VOID LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
BEGIN
 PERFORM pg_advisory_xact_lock(734781940);
 UPDATE edda_ingestion.work w SET priority=greatest(w.base_priority,coalesce((SELECT max(i.priority) FROM edda_ingestion.work_interest i WHERE i.job_id=w.id AND i.expires_at>clock_timestamp()),0)) WHERE w.state IN ('queued','retry_wait','waiting_for_source');
 UPDATE edda_ingestion.work w SET state='failed',last_error='interest_expired',updated_at=clock_timestamp() WHERE w.interest_managed AND w.state IN ('queued','retry_wait','waiting_for_source') AND NOT EXISTS(SELECT 1 FROM edda_ingestion.work_interest i WHERE i.job_id=w.id AND i.expires_at>clock_timestamp());
END $$;

CREATE FUNCTION edda_ingestion.enqueue_interest(p JSONB,p_key TEXT,p_priority INTEGER,p_until TIMESTAMPTZ) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE v_systems TEXT[];v_scope NUMERIC[];v_reasons TEXT[];v_tier TEXT;v_policy TEXT;v_generation BIGINT;v_revision INTEGER;v_after TIMESTAMPTZ;
 v_retry INTEGER;v_attempts INTEGER;v_bytes BIGINT;v_bodies BIGINT;v_key TEXT;v_id TEXT;v_prior edda_ingestion.work%ROWTYPE;v_stronger BOOLEAN;v_new BOOLEAN;v_count BIGINT;v_state TEXT;v_priority INTEGER;
BEGIN
 IF p IS NULL OR jsonb_typeof(p)<>'object' OR pg_column_size(p)>65536 OR p_key IS NULL OR p_key!~'^[a-fA-F0-9]{64}$' OR p_priority IS NULL OR p_priority NOT BETWEEN 0 AND 100
 OR p_until IS NULL OR p_until<=clock_timestamp() OR p_until>clock_timestamp()+interval '1 day'
 OR NOT(p ?& ARRAY['systems','tier','priority','reasons','policy_version','required_generation','required_revision','required_observed_after','retry_seconds','max_attempts','max_bytes','max_bodies'])
 OR EXISTS(SELECT 1 FROM jsonb_object_keys(p) k WHERE k<>ALL(ARRAY['systems','tier','priority','reasons','policy_version','required_generation','required_revision','required_observed_after','retry_seconds','max_attempts','max_bytes','max_bodies']))
 THEN RAISE EXCEPTION 'invalid bounded job interest';END IF;
 IF jsonb_typeof(p->'systems')<>'array' OR jsonb_array_length(p->'systems') NOT BETWEEN 1 AND 64
 OR jsonb_typeof(p->'reasons')<>'array' OR jsonb_array_length(p->'reasons') NOT BETWEEN 1 AND 16 THEN RAISE EXCEPTION 'invalid job scope/reasons';END IF;
 IF EXISTS(SELECT 1 FROM jsonb_array_elements(p->'systems') v WHERE jsonb_typeof(v)<>'string' OR v#>>'{}'!~'^[0-9]{1,20}$')
 OR EXISTS(SELECT 1 FROM jsonb_array_elements(p->'reasons') v WHERE jsonb_typeof(v)<>'string' OR v#>>'{}'!~'^[A-Za-z0-9_.-]{1,64}$') THEN RAISE EXCEPTION 'invalid scope identity/reason';END IF;
 SELECT array_agg(DISTINCT v::numeric ORDER BY v::numeric) INTO v_scope FROM jsonb_array_elements_text(p->'systems') v;
 IF EXISTS(SELECT 1 FROM unnest(v_scope) v WHERE v<0 OR v>18446744073709551615) THEN RAISE EXCEPTION 'system address outside unsigned range';END IF;
 SELECT array_agg(v::text ORDER BY v) INTO v_systems FROM unnest(v_scope) v;
 SELECT array_agg(DISTINCT v ORDER BY v) INTO v_reasons FROM jsonb_array_elements_text(p->'reasons') v;
 v_tier:=p->>'tier';v_policy:=p->>'policy_version';v_generation:=(p->>'required_generation')::bigint;v_revision:=(p->>'required_revision')::integer;
 v_retry:=(p->>'retry_seconds')::integer;v_attempts:=(p->>'max_attempts')::integer;v_bytes:=(p->>'max_bytes')::bigint;v_bodies:=(p->>'max_bodies')::bigint;
 IF v_tier IS NULL OR v_tier NOT IN ('system_coordinates','body_details','body_materials') OR v_policy IS NULL OR v_policy!~'^[A-Za-z0-9_.-]{1,128}$'
 OR v_generation IS NULL OR v_generation<0 OR v_revision IS NULL OR v_revision NOT BETWEEN 1 AND 65535 OR v_retry IS NULL OR v_retry NOT BETWEEN 1 AND 86400
 OR v_attempts IS NULL OR v_attempts NOT BETWEEN 1 AND 5 OR v_bytes IS NULL OR v_bytes NOT BETWEEN 1 AND 67108864 OR v_bodies IS NULL OR v_bodies NOT BETWEEN 1 AND 100000
 THEN RAISE EXCEPTION 'invalid finite job policy/budgets';END IF;
 IF p->'required_observed_after'<>'null'::jsonb THEN
  IF p->>'required_observed_after'!~'^[0-9]{4}-[0-9]{2}-[0-9]{2}T' OR length(p->>'required_observed_after')>64 THEN RAISE EXCEPTION 'invalid source freshness';END IF;
  v_after:=(p->>'required_observed_after')::timestamptz;
 END IF;
 PERFORM pg_advisory_xact_lock(734781940);
 DELETE FROM edda_ingestion.work_interest WHERE (interest_key,job_id) IN (SELECT interest_key,job_id FROM edda_ingestion.work_interest WHERE expires_at<=clock_timestamp() ORDER BY expires_at LIMIT 256);
 SELECT count(*) INTO v_count FROM (SELECT 1 FROM edda_ingestion.work_interest LIMIT 32768) bounded;
 IF v_count>=32768 THEN RAISE EXCEPTION 'job interest capacity reached';END IF;
 v_key:=edda_ingestion.work_key(v_systems,v_tier);
 SELECT * INTO v_prior FROM edda_ingestion.work WHERE request_key=v_key FOR UPDATE;v_new:=NOT FOUND;
 IF v_new THEN
  SELECT count(*) INTO v_count FROM (SELECT 1 FROM edda_ingestion.work LIMIT 8192) bounded;
  IF v_count>=8192 THEN RAISE EXCEPTION 'durable work history capacity reached';END IF;
  v_id:=gen_random_uuid()::text;
  INSERT INTO edda_ingestion.work(id,request_key,systems,tier,priority,reasons,policy_version,required_generation,required_revision,required_observed_after,state,max_attempts,retry_deadline,max_bytes,max_bodies,base_priority,interest_managed)
  VALUES(v_id,v_key,v_scope,v_tier,0,v_reasons,v_policy,v_generation,v_revision,v_after,'queued',v_attempts,clock_timestamp()+v_retry*interval '1 second',v_bytes,v_bodies,0,true);
 ELSE
  v_id:=v_prior.id;
  SELECT array_agg(DISTINCT v ORDER BY v) INTO v_reasons FROM unnest(v_prior.reasons||v_reasons) v;
  IF cardinality(v_reasons)>16 THEN RAISE EXCEPTION 'coalesced reason budget exceeded';END IF;
  v_stronger:=v_prior.required_generation<v_generation OR v_prior.required_revision<v_revision OR (v_after IS NOT NULL AND (v_prior.required_observed_after IS NULL OR v_prior.required_observed_after<v_after))
   OR v_prior.max_bytes>v_bytes OR v_prior.max_bodies>v_bodies OR v_prior.max_attempts>v_attempts OR v_prior.policy_version<>v_policy;
  IF v_stronger AND v_prior.state='leased' THEN
   UPDATE edda_ingestion.attempt SET state='cancelled',finished_at=clock_timestamp(),error_code='requirements_changed' WHERE job_id=v_id AND fence=v_prior.fence AND state='running';
  END IF;
  UPDATE edda_ingestion.work SET reasons=v_reasons,required_generation=greatest(required_generation,v_generation),required_revision=greatest(required_revision,v_revision),required_observed_after=greatest(required_observed_after,v_after),
   policy_version=CASE WHEN v_stronger THEN v_policy ELSE policy_version END,state=CASE WHEN v_stronger THEN 'queued' ELSE state END,attempts=CASE WHEN v_stronger THEN 0 ELSE attempts END,
   fence=fence+CASE WHEN v_stronger THEN 1 ELSE 0 END,worker_id=CASE WHEN v_stronger THEN NULL ELSE worker_id END,lease_until=CASE WHEN v_stronger THEN NULL ELSE lease_until END,
   available_at=CASE WHEN v_stronger THEN clock_timestamp() ELSE available_at END,retry_deadline=CASE WHEN v_stronger THEN clock_timestamp()+v_retry*interval '1 second' ELSE retry_deadline END,
   max_bytes=least(max_bytes,v_bytes),max_bodies=least(max_bodies,v_bodies),max_attempts=least(max_attempts,v_attempts),receipt=CASE WHEN v_stronger THEN NULL ELSE receipt END,last_error=CASE WHEN v_stronger THEN NULL ELSE last_error END,updated_at=clock_timestamp() WHERE id=v_id;
 END IF;
 SELECT count(*) INTO v_count FROM (SELECT 1 FROM edda_ingestion.attempt WHERE job_id=v_id LIMIT 128) bounded;
 IF v_count>=128 THEN RAISE EXCEPTION 'job attempt history capacity reached';END IF;
 INSERT INTO edda_ingestion.work_interest VALUES(p_key,v_id,p_priority,p_until) ON CONFLICT(interest_key,job_id) DO UPDATE SET priority=EXCLUDED.priority,expires_at=EXCLUDED.expires_at;
 UPDATE edda_ingestion.work SET state=CASE WHEN interest_managed AND last_error='interest_expired' THEN 'queued' ELSE state END,
  attempts=CASE WHEN interest_managed AND last_error='interest_expired' THEN 0 ELSE attempts END,
  available_at=CASE WHEN interest_managed AND last_error='interest_expired' THEN clock_timestamp() ELSE available_at END,
  retry_deadline=CASE WHEN interest_managed AND last_error='interest_expired' THEN clock_timestamp()+v_retry*interval '1 second' ELSE retry_deadline END,
  last_error=CASE WHEN interest_managed AND last_error='interest_expired' THEN NULL ELSE last_error END WHERE id=v_id;
 PERFORM edda_ingestion.refresh_work_interests();
 IF edda_ingestion.choose_source(v_id) IS NULL THEN UPDATE edda_ingestion.work SET state='waiting_for_source',last_error='accessible_source_unavailable',available_at=clock_timestamp()+interval '30 seconds' WHERE id=v_id AND state='queued';END IF;
 SELECT state,priority INTO v_state,v_priority FROM edda_ingestion.work WHERE id=v_id;
 RETURN jsonb_build_object('job_id',v_id,'status',CASE WHEN v_new THEN 'accepted' ELSE 'coalesced' END,'reopened',coalesce(v_stronger,false),'work_state',v_state,'priority',v_priority);
END $$;

CREATE FUNCTION edda_ingestion.withdraw_interests(p_keys TEXT[]) RETURNS VOID LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
BEGIN
 IF p_keys IS NULL OR cardinality(p_keys)>512 OR coalesce(array_ndims(p_keys),1)<>1 OR EXISTS(SELECT 1 FROM unnest(p_keys) v WHERE v IS NULL OR v!~'^[a-fA-F0-9]{64}$') THEN RAISE EXCEPTION 'invalid bounded interest keys';END IF;
 PERFORM pg_advisory_xact_lock(734781940);DELETE FROM edda_ingestion.work_interest WHERE interest_key=ANY(p_keys);PERFORM edda_ingestion.refresh_work_interests();
END $$;
CREATE FUNCTION edda_ingestion.retain_interest_jobs(p_key TEXT,p_ids TEXT[]) RETURNS VOID LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
BEGIN
 IF p_key IS NULL OR p_key!~'^[a-fA-F0-9]{64}$' OR p_ids IS NULL OR cardinality(p_ids)>64 OR coalesce(array_ndims(p_ids),1)<>1 OR EXISTS(SELECT 1 FROM unnest(p_ids) v WHERE v IS NULL OR v!~'^[a-fA-F0-9-]{36}$') THEN RAISE EXCEPTION 'invalid bounded interest set';END IF;
 PERFORM pg_advisory_xact_lock(734781940);DELETE FROM edda_ingestion.work_interest WHERE interest_key=p_key AND NOT(job_id=ANY(p_ids));PERFORM edda_ingestion.refresh_work_interests();
END $$;
CREATE FUNCTION edda_ingestion.work_states(p_ids TEXT[]) RETURNS TABLE(id TEXT,state TEXT) LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$
BEGIN
 IF p_ids IS NULL OR cardinality(p_ids)>64 OR coalesce(array_ndims(p_ids),1)<>1 OR EXISTS(SELECT 1 FROM unnest(p_ids) v WHERE v IS NULL OR v!~'^[a-fA-F0-9-]{36}$') THEN RAISE EXCEPTION 'invalid bounded work read';END IF;
 RETURN QUERY SELECT w.id,w.state FROM edda_ingestion.work w WHERE w.id=ANY(p_ids) ORDER BY w.id;
END $$;
CREATE FUNCTION edda_ingestion.active_lease_systems() RETURNS BIGINT[] LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$
DECLARE v_ids BIGINT[];
BEGIN
 SELECT coalesce(array_agg(id ORDER BY id),'{}'::bigint[]) INTO v_ids FROM (SELECT DISTINCT s.id FROM edda_ingestion.work w CROSS JOIN LATERAL unnest(w.systems) address JOIN edda_catalog.system_catalog s ON s.system_address=address WHERE w.state='leased' AND w.lease_until>clock_timestamp() ORDER BY s.id LIMIT 129) bounded;
 IF cardinality(v_ids)>128 THEN RAISE EXCEPTION 'active lease projection exceeds bound';END IF;RETURN v_ids;
END $$;

CREATE FUNCTION edda_ingestion.invalidate_lease_guards() RETURNS TRIGGER LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$
BEGIN
 IF (TG_OP='INSERT' AND NEW.state='leased') OR (TG_OP='DELETE' AND OLD.state='leased')
 OR (TG_OP='UPDATE' AND (OLD.state='leased' OR NEW.state='leased') AND (OLD.state,OLD.lease_until,OLD.fence,OLD.systems) IS DISTINCT FROM (NEW.state,NEW.lease_until,NEW.fence,NEW.systems))
 THEN PERFORM edda_retention.invalidate_guards();END IF;RETURN NULL;
END $$;
CREATE TRIGGER invalidate_lease_guards AFTER INSERT OR UPDATE OR DELETE ON edda_ingestion.work FOR EACH ROW EXECUTE FUNCTION edda_ingestion.invalidate_lease_guards();
REVOKE ALL ON ALL FUNCTIONS IN SCHEMA edda_ingestion FROM PUBLIC;
