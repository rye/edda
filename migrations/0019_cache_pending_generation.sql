-- Owner: edda-cache. One bounded private generation fence, never a DTO history.
ALTER TABLE edda_cache.interest
 ADD COLUMN pending_generation TEXT,
 ADD COLUMN pending_source_revision NUMERIC(20,0),
 ADD COLUMN pending_projection_sha256 TEXT,
 ADD COLUMN pending_detected_at TIMESTAMPTZ,
 ADD CONSTRAINT bounded_pending_generation CHECK (
  (pending_generation IS NULL AND pending_source_revision IS NULL AND pending_projection_sha256 IS NULL AND pending_detected_at IS NULL)
  OR (pending_generation IS NOT NULL AND pending_source_revision IS NOT NULL AND pending_projection_sha256 IS NOT NULL AND pending_detected_at IS NOT NULL
   AND pending_generation~'^[a-fA-F0-9]{64}$' AND pending_generation<>source_generation
   AND pending_source_revision BETWEEN 0 AND 18446744073709551615
   AND pending_projection_sha256~'^[a-f0-9]{64}$' AND isfinite(pending_detected_at))
 );

CREATE OR REPLACE FUNCTION edda_cache.accept_interest(p JSONB) RETURNS JSONB LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE v_policy JSONB;v_previous edda_cache.interest%ROWTYPE;v_revision BIGINT;v_source NUMERIC;v_hash TEXT;v_changed BOOLEAN:=false;
BEGIN
 PERFORM pg_advisory_xact_lock(734781940);v_policy:=edda_cache.service_policy();
 p:=edda_cache.checked_interest(p,v_policy->>'commander_id');v_source:=(p->>'source_revision')::numeric;
 SELECT * INTO v_previous FROM edda_cache.interest WHERE commander_id=v_policy->>'commander_id' FOR UPDATE;
 IF FOUND THEN
  IF v_previous.source_generation IS DISTINCT FROM p->>'source_generation' THEN
   v_hash:=encode(sha256(convert_to(p::text,'UTF8')),'hex');
   -- A lower source revision cannot overwrite the highest evidence from this
   -- pending generation. A conflicting equal revision also fences old reviews.
   IF v_previous.pending_generation IS DISTINCT FROM p->>'source_generation'
    OR v_source>v_previous.pending_source_revision
    OR (v_source=v_previous.pending_source_revision AND v_hash<>v_previous.pending_projection_sha256) THEN
    UPDATE edda_cache.interest SET pending_generation=p->>'source_generation',pending_source_revision=v_source,
     pending_projection_sha256=v_hash,pending_detected_at=CASE WHEN pending_generation=p->>'source_generation' THEN pending_detected_at ELSE clock_timestamp() END,
     revision=revision+1,updated_at=clock_timestamp() WHERE commander_id=v_previous.commander_id RETURNING * INTO v_previous;
    v_changed:=true;
   END IF;
   -- Do not RAISE after invalidation: the implicit transaction must commit the
   -- fence even when the caller does not yet have operator adoption authority.
   RETURN jsonb_build_object('status','reconciliation_required','changed',v_changed,'projection_changed',false,'pending_changed',v_changed,
    'interest_revision',v_previous.revision,'pending_generation',v_previous.pending_generation,'pending_source_revision',v_previous.pending_source_revision::text);
  END IF;
  -- Once fenced, ordinary polling of the adopted generation cannot change or
  -- clear the review target, position or original source/receipt timestamps.
  IF v_previous.pending_generation IS NOT NULL THEN
   IF v_source>=v_previous.source_revision THEN
    IF v_source=v_previous.source_revision AND (v_previous.projection->'confirmed_position',v_previous.projection->'observed_at',v_previous.projection->'received_at_unix') IS DISTINCT FROM (p->'confirmed_position',p->'observed_at',p->'received_at_unix') THEN RAISE EXCEPTION 'interest changed location/source time at same revision';END IF;
    IF v_previous.projection->'confirmed_position'<>'null'::jsonb AND p->'confirmed_position'='null'::jsonb THEN RAISE EXCEPTION 'confirmed interest cannot be erased in same generation';END IF;
   END IF;
   RETURN jsonb_build_object('status','reconciliation_required','changed',false,'projection_changed',false,'pending_changed',false,
    'stale_update',v_source<v_previous.source_revision,'interest_revision',v_previous.revision,
    'pending_generation',v_previous.pending_generation,'pending_source_revision',v_previous.pending_source_revision::text);
  END IF;
  IF v_source<v_previous.source_revision THEN RETURN jsonb_build_object('changed',false,'stale_update',true);END IF;
  IF v_source=v_previous.source_revision THEN
   IF (v_previous.projection->'confirmed_position',v_previous.projection->'observed_at',v_previous.projection->'received_at_unix') IS DISTINCT FROM (p->'confirmed_position',p->'observed_at',p->'received_at_unix') THEN RAISE EXCEPTION 'interest changed location/source time at same revision';END IF;
   IF p=v_previous.projection THEN RETURN jsonb_build_object('changed',false,'stale_update',false,'interest_revision',v_previous.revision);END IF;
  END IF;
  IF v_previous.projection->'confirmed_position'<>'null'::jsonb AND p->'confirmed_position'='null'::jsonb THEN RAISE EXCEPTION 'confirmed interest cannot be erased in same generation';END IF;
 END IF;
 v_revision:=coalesce(v_previous.revision,0)+1;
 INSERT INTO edda_cache.interest(commander_id,source_generation,source_revision,projection,revision) VALUES(p->>'commander_id',p->>'source_generation',v_source,p,v_revision)
 ON CONFLICT(commander_id) DO UPDATE SET source_generation=EXCLUDED.source_generation,source_revision=EXCLUDED.source_revision,projection=EXCLUDED.projection,revision=EXCLUDED.revision,updated_at=clock_timestamp();
 RETURN jsonb_build_object('changed',true,'interest_revision',v_revision,'position_known',p->'confirmed_position'<>'null'::jsonb);
END $$;

CREATE OR REPLACE FUNCTION edda_cache.reconcile_interest(p_projection JSONB,p_policy_revision BIGINT,p_interest_revision BIGINT,p_previous_generation TEXT,p_adopted_generation TEXT,p_actor TEXT,p_reason TEXT) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE v_policy JSONB;v_revision BIGINT;v_previous edda_cache.interest%ROWTYPE;v_projection JSONB;v_id BIGINT;v_next BIGINT;v_source NUMERIC;
BEGIN
 IF p_policy_revision IS NULL OR p_policy_revision<1 OR p_interest_revision IS NULL OR p_interest_revision<1
 OR p_previous_generation IS NULL OR p_previous_generation!~'^[a-fA-F0-9]{64}$'
 OR p_adopted_generation IS NULL OR p_adopted_generation!~'^[a-fA-F0-9]{64}$'
 OR p_previous_generation=p_adopted_generation OR p_actor IS NULL OR p_actor!~'^[A-Za-z0-9_.-]{1,128}$'
 OR p_reason IS NULL OR p_reason!~'^[A-Za-z0-9_.-]{1,64}$'
 THEN RAISE EXCEPTION 'invalid bounded interest reconciliation';END IF;
 PERFORM pg_advisory_xact_lock(734781940);v_policy:=edda_cache.service_policy();
 SELECT revision INTO STRICT v_revision FROM edda_cache.policy WHERE singleton FOR UPDATE;
 IF v_revision<>p_policy_revision THEN RAISE EXCEPTION 'cache policy changed; re-read before reconciliation';END IF;
 SELECT * INTO STRICT v_previous FROM edda_cache.interest WHERE commander_id=v_policy->>'commander_id' FOR UPDATE;
 IF v_previous.revision<>p_interest_revision OR v_previous.source_generation<>p_previous_generation THEN RAISE EXCEPTION 'interest changed; re-read before reconciliation';END IF;
 v_projection:=edda_cache.checked_interest(p_projection,v_policy->>'commander_id');v_source:=(v_projection->>'source_revision')::numeric;
 IF v_projection->>'source_generation' IS DISTINCT FROM p_adopted_generation THEN RAISE EXCEPTION 'new generation does not match reviewed projection';END IF;
 IF v_previous.pending_generation IS NOT NULL AND (p_adopted_generation<>v_previous.pending_generation
  OR v_source<v_previous.pending_source_revision
  OR (v_source=v_previous.pending_source_revision AND encode(sha256(convert_to(v_projection::text,'UTF8')),'hex')<>v_previous.pending_projection_sha256))
 THEN RAISE EXCEPTION 'pending generation changed; review its latest projection before reconciliation';END IF;
 IF v_previous.projection->'confirmed_position'<>'null'::jsonb AND v_projection->'confirmed_position'='null'::jsonb THEN RAISE EXCEPTION 'generation adoption cannot erase confirmed location';END IF;
 IF (SELECT count(*) FROM edda_cache.interest_reconciliation)>=4096 THEN RAISE EXCEPTION 'interest reconciliation audit capacity reached';END IF;
 v_next:=v_previous.revision+1;
 INSERT INTO edda_cache.interest_reconciliation(commander_id,policy_revision,previous_interest_revision,adopted_interest_revision,previous_projection,adopted_projection,actor,reason,operator_login)
 VALUES(v_previous.commander_id,v_revision,v_previous.revision,v_next,v_previous.projection,v_projection,p_actor,p_reason,session_user) RETURNING id INTO v_id;
 -- Projection, audit, fence clearance and guard invalidation commit together.
 UPDATE edda_cache.interest SET source_generation=v_projection->>'source_generation',source_revision=v_source,
  projection=v_projection,revision=v_next,pending_generation=NULL,pending_source_revision=NULL,pending_projection_sha256=NULL,pending_detected_at=NULL,
  updated_at=clock_timestamp() WHERE commander_id=v_previous.commander_id;
 RETURN jsonb_build_object('status','adopted','audit_id',v_id,'policy_revision',v_revision,'interest_revision',v_next,
  'previous_generation',p_previous_generation,'adopted_generation',p_adopted_generation,'position_known',v_projection->'confirmed_position'<>'null'::jsonb);
END $$;

CREATE OR REPLACE FUNCTION edda_cache.execute_saved_plan(p_id UUID,p_generation BIGINT) RETURNS JSONB LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE v JSONB;
BEGIN
 PERFORM pg_advisory_xact_lock(734781940);v:=edda_cache.service_policy();
 IF NOT(v->>'allow_eviction')::boolean THEN RAISE EXCEPTION 'cache eviction is disabled by policy';END IF;
 IF EXISTS(SELECT 1 FROM edda_cache.interest WHERE commander_id=v->>'commander_id' AND pending_generation IS NOT NULL) THEN RAISE EXCEPTION 'interest generation reconciliation required; eviction refused';END IF;
 RETURN edda_retention.execute_eviction(p_id,p_generation);
END $$;

CREATE OR REPLACE FUNCTION edda_cache.refresh_protection() RETURNS JSONB LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' SET TimeZone='UTC' AS $$
DECLARE v JSONB;v_interest JSONB;v_center FLOAT8[];v_pins BIGINT[];v_near BIGINT[];v_leases BIGINT[];v_ids BIGINT[];v_reasons TEXT[];v_generation BIGINT;v_guard JSONB;v_snapshot JSONB;
BEGIN
 PERFORM pg_advisory_xact_lock(734781940);v:=edda_cache.service_policy();
 IF EXISTS(SELECT 1 FROM edda_cache.interest WHERE commander_id=v->>'commander_id' AND pending_generation IS NOT NULL) THEN
  IF (edda_retention.guard_status()->>'complete')::boolean THEN PERFORM edda_retention.invalidate_guards();END IF;
  RETURN jsonb_build_object('complete',false,'reason','interest_generation_reconciliation_required');
 END IF;
 SELECT projection INTO v_interest FROM edda_cache.interest WHERE commander_id=v->>'commander_id';
 IF v_interest IS NULL OR v_interest->'confirmed_position'='null'::jsonb THEN RAISE EXCEPTION 'confirmed commander interest unavailable; eviction refused';END IF;
 v_center:=ARRAY[(v_interest->'confirmed_position'->>'x')::float8,(v_interest->'confirmed_position'->>'y')::float8,(v_interest->'confirmed_position'->>'z')::float8];
 SELECT coalesce(array_agg(system_id ORDER BY system_id),'{}'::bigint[]) INTO v_pins FROM edda_cache.pin;
 IF cardinality(v_pins)>(v->>'max_pins')::integer THEN RAISE EXCEPTION 'pin projection exceeds configured bound';END IF;
 SELECT coalesce(array_agg(system_id ORDER BY system_id),'{}'::bigint[]) INTO v_near FROM (SELECT system_id FROM edda_catalog.system_positions WHERE public.cube(ARRAY[x_ly,y_ly,z_ly]) OPERATOR(public.<@) public.cube_enlarge(public.cube(v_center),(v->>'protected_radius_ly')::float8,3) AND public.cube(ARRAY[x_ly,y_ly,z_ly]) OPERATOR(public.<->) public.cube(v_center)<=(v->>'protected_radius_ly')::float8 ORDER BY system_id LIMIT 100001) bounded;
 IF cardinality(v_near)>100000 THEN RAISE EXCEPTION 'protected region exceeds complete projection budget';END IF;
 v_leases:=edda_ingestion.active_lease_systems();
 SELECT coalesce(array_agg(system_id ORDER BY system_id),'{}'::bigint[]),coalesce(array_agg(reason ORDER BY system_id),'{}'::text[]) INTO v_ids,v_reasons FROM (
  SELECT DISTINCT ON(system_id) system_id,reason FROM (SELECT unnest(v_pins) system_id,'pin'::text reason,1 priority UNION ALL SELECT unnest(v_near),'commander_protected',2 UNION ALL SELECT unnest(v_leases),'active_lease',3) all_guards ORDER BY system_id,priority
 ) chosen;
 IF cardinality(v_ids)>100000 THEN RAISE EXCEPTION 'combined protection exceeds bound';END IF;
 SELECT generation INTO STRICT v_generation FROM edda_catalog.catalog_state WHERE singleton;v_guard:=edda_retention.guard_status();
 v_snapshot:=edda_retention.replace_guards(v_generation,(v_guard->>'revision')::bigint,v->>'version',(v->>'protection_ttl_seconds')::integer,v_ids,v_reasons);
 RETURN jsonb_build_object('complete',true,'protection_revision',v_snapshot->'revision','catalog_generation',v_generation,'guarded_systems',cardinality(v_ids),'pinned_systems',cardinality(v_pins),'commander_protected_systems',cardinality(v_near),'active_lease_systems',cardinality(v_leases),'valid_until',v_snapshot->'valid_until');
END $$;

CREATE OR REPLACE FUNCTION edda_cache.set_background_work(p_addresses NUMERIC[]) RETURNS JSONB LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE v JSONB;v_interest JSONB;v_address NUMERIC;v_key TEXT;v_jobs TEXT[]:='{}';v_id BIGINT;v_pin BOOLEAN;v_distance FLOAT8;v_center FLOAT8[];v_stale BOOLEAN;v_time TIMESTAMPTZ;v_score INTEGER;v_reason TEXT;v_generation BIGINT;v_request JSONB;v_result JSONB;
BEGIN
 PERFORM pg_advisory_xact_lock(734781940);v:=edda_cache.service_policy();
 IF p_addresses IS NULL OR cardinality(p_addresses)>(v->>'background_job_slots')::integer OR coalesce(array_ndims(p_addresses),1)<>1 OR cardinality(p_addresses)<>(SELECT count(DISTINCT x) FROM unnest(p_addresses) x) THEN RAISE EXCEPTION 'background scope exceeds reserved slots';END IF;
 IF EXISTS(SELECT 1 FROM edda_cache.interest WHERE commander_id=v->>'commander_id' AND pending_generation IS NOT NULL) THEN
  v_key:=encode(sha256(convert_to('cache-background:'||(v->>'commander_id'),'UTF8')),'hex');
  PERFORM edda_ingestion.retain_interest_jobs(v_key,v_jobs);
  RETURN jsonb_build_object('status','reconciliation_required','job_ids',v_jobs,'count',0);
 END IF;
 SELECT projection INTO v_interest FROM edda_cache.interest WHERE commander_id=v->>'commander_id';
 IF v_interest->'confirmed_position'<>'null'::jsonb THEN v_center:=ARRAY[(v_interest->'confirmed_position'->>'x')::float8,(v_interest->'confirmed_position'->>'y')::float8,(v_interest->'confirmed_position'->>'z')::float8];END IF;
 v_time:=edda_cache.safe_time(v_interest->>'observed_at');
 v_stale:=coalesce((v_interest->>'transport_gap')::boolean,true) OR v_time IS NULL OR v_time>clock_timestamp() OR v_time<clock_timestamp()-(v->>'stale_after_seconds')::integer*interval '1 second';
 v_key:=encode(sha256(convert_to('cache-background:'||(v->>'commander_id'),'UTF8')),'hex');
 FOREACH v_address IN ARRAY p_addresses LOOP
  SELECT s.id,EXISTS(SELECT 1 FROM edda_cache.pin WHERE system_id=s.id),CASE WHEN p.system_id IS NOT NULL AND v_center IS NOT NULL THEN public.cube(ARRAY[p.x_ly,p.y_ly,p.z_ly]) OPERATOR(public.<->) public.cube(v_center) ELSE NULL END INTO v_id,v_pin,v_distance FROM edda_catalog.system_catalog s LEFT JOIN edda_catalog.system_positions p ON p.system_id=s.id WHERE s.system_address=v_address;
  IF NOT FOUND OR v_address IS NULL OR (NOT v_pin AND (v_distance IS NULL OR v_distance>(v->>'protected_radius_ly')::float8)) THEN RAISE EXCEPTION 'background work is outside pins/confirmed interest';END IF;
  IF v_pin THEN v_score:=100;v_reason:='operator_pin';ELSE v_score:=CASE WHEN v_stale THEN 35 ELSE 75 END-floor(v_distance/greatest((v->>'protected_radius_ly')::float8,1.0)*10.0)::integer;v_reason:=CASE WHEN v_stale THEN 'stale_confirmed_interest' ELSE 'confirmed_interest' END;END IF;
  v_generation:=0;IF edda_cache.evicted_gap(v_address,'body_materials',(v->>'minimum_normalizer_revision')::integer) THEN SELECT generation INTO STRICT v_generation FROM edda_catalog.catalog_state WHERE singleton;END IF;
  v_request:=jsonb_build_object('systems',jsonb_build_array(v_address::text),'tier','body_materials','priority',0,'reasons',jsonb_build_array(v_reason),'policy_version',v->>'version','required_generation',v_generation,'required_revision',(v->>'minimum_normalizer_revision')::integer,'required_observed_after',NULL,'retry_seconds',3600,'max_attempts',3,'max_bytes',(v->>'max_job_bytes')::bigint,'max_bodies',(v->>'max_job_bodies')::bigint);
  v_result:=edda_ingestion.enqueue_interest(v_request,v_key,v_score,clock_timestamp()+interval '60 seconds');v_jobs:=v_jobs||ARRAY[v_result->>'job_id'];
 END LOOP;
 PERFORM edda_ingestion.retain_interest_jobs(v_key,v_jobs);RETURN jsonb_build_object('job_ids',v_jobs,'count',cardinality(v_jobs));
END $$;

