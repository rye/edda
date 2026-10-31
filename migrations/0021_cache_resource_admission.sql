-- Owner: edda-cache. Resource policy/observations remain ingestion-owned.
-- Derived intent allocations are conservative additions to already queued work.
CREATE FUNCTION edda_cache.resource_requirement(p_additional BIGINT,p_exclude TEXT) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE v JSONB;r JSONB;existing BIGINT;background BIGINT;total BIGINT;factor INTEGER;
BEGIN
 IF p_additional IS NULL OR p_additional NOT BETWEEN 0 AND 4294967296
 OR (p_exclude IS NOT NULL AND p_exclude!~'^[a-fA-F0-9]{8}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{12}$')
 THEN RAISE EXCEPTION 'invalid bounded cache resource requirement';END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8);
 v:=edda_cache.service_policy();
 SELECT coalesce(sum((frozen_policy->>'max_job_bytes')::bigint*CASE WHEN cardinality(systems)=0 THEN (frozen_policy->>'max_scope_systems')::integer ELSE cardinality(systems) END),0)::bigint
 INTO existing FROM edda_cache.demand WHERE state='active' AND expires_at>clock_timestamp() AND (p_exclude IS NULL OR id<>p_exclude);
 background:=(v->>'max_job_bytes')::bigint*(v->>'background_job_slots')::integer;
 total:=existing+background+p_additional;
 r:=edda_ingestion.resource_admission(0,0,0);factor:=coalesce((r->>'database_growth_factor')::integer,1);
 IF total*factor>1099511627776 THEN
  RETURN r||jsonb_build_object('allowed',false,'reason','resource_projected_commitments_bound','cache_reserved_intent_bytes',total);
 END IF;
 r:=edda_ingestion.resource_admission(total*factor,0,total);
 RETURN r||jsonb_build_object('cache_reserved_intent_bytes',total,'cache_intent_reservation_accounting','conservative_in_addition_to_pending_work');
END $$;

CREATE FUNCTION edda_cache.validate_resource_admission() RETURNS TRIGGER
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE needed BIGINT;r JSONB;
BEGIN
 -- validate_demand runs first and freezes/validates the typed policy and scope.
 -- Never accept NEW.reserved_bytes or a caller's free-space estimate as evidence.
 needed:=(NEW.frozen_policy->>'max_job_bytes')::bigint*CASE WHEN cardinality(NEW.systems)=0 THEN (NEW.frozen_policy->>'max_scope_systems')::integer ELSE cardinality(NEW.systems) END;
 r:=edda_cache.resource_requirement(needed,NEW.id);
 IF r->'allowed' IS DISTINCT FROM 'true'::jsonb THEN RAISE EXCEPTION 'cache resource admission refused: %',r->>'reason';END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER zz_resource_demand BEFORE INSERT ON edda_cache.demand FOR EACH ROW EXECUTE FUNCTION edda_cache.validate_resource_admission();

CREATE OR REPLACE FUNCTION edda_cache.queue_demand_work(p_id UUID,p_address NUMERIC) RETURNS JSONB LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE v edda_cache.demand%ROWTYPE;v_policy JSONB;v_revision BIGINT;v_generation BIGINT;v_request JSONB;v_result JSONB;v_job TEXT;v_state TEXT;v_resources JSONB;
BEGIN
 PERFORM pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8);v_policy:=edda_cache.service_policy();SELECT revision INTO STRICT v_revision FROM edda_cache.policy WHERE singleton;
 SELECT * INTO STRICT v FROM edda_cache.demand WHERE id=p_id::text FOR UPDATE;
 IF v.state<>'active' OR v.expires_at<=clock_timestamp() OR v.policy_revision<>v_revision OR v.frozen_policy<>v_policy OR p_address IS NULL OR NOT(p_address=ANY(v.systems)) THEN RAISE EXCEPTION 'demand scope expired/changed/unavailable';END IF;
 v_generation:=v.required_generation;
 IF edda_cache.evicted_gap(p_address,v.request->>'tier',(v_policy->>'minimum_normalizer_revision')::integer) THEN SELECT greatest(v_generation,generation) INTO v_generation FROM edda_catalog.catalog_state WHERE singleton;END IF;
 SELECT job_id INTO v_job FROM edda_cache.demand_work WHERE demand_id=v.id AND system_address=p_address;
 IF v_job IS NOT NULL AND v_generation=v.required_generation THEN
  SELECT state INTO v_state FROM edda_ingestion.work_states(ARRAY[v_job]);
  RETURN jsonb_build_object('job_id',v_job,'work_state',v_state,'status','coalesced');
 END IF;
 v_resources:=edda_cache.resource_requirement(0,NULL);
 IF v_resources->'allowed' IS DISTINCT FROM 'true'::jsonb THEN RETURN jsonb_build_object('status','resource_deferred','resources',v_resources,'job_id',NULL);END IF;
 v_request:=jsonb_build_object('systems',jsonb_build_array(p_address::text),'tier',v.request->>'tier','priority',0,'reasons',jsonb_build_array('explicit_demand'),'policy_version',v_policy->>'version','required_generation',v_generation,'required_revision',(v_policy->>'minimum_normalizer_revision')::integer,'required_observed_after',NULL,'retry_seconds',3600,'max_attempts',3,'max_bytes',(v_policy->>'max_job_bytes')::bigint,'max_bodies',(v_policy->>'max_job_bodies')::bigint);
 v_result:=edda_ingestion.enqueue_interest(v_request,encode(sha256(convert_to('cache-demand:'||v.id,'UTF8')),'hex'),90,v.expires_at);
 INSERT INTO edda_cache.demand_work VALUES(v.id,v_result->>'job_id',p_address) ON CONFLICT(demand_id,system_address) DO NOTHING;
 RETURN v_result;
END $$;

CREATE OR REPLACE FUNCTION edda_cache.set_background_work(p_addresses NUMERIC[]) RETURNS JSONB LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE v JSONB;v_interest JSONB;v_address NUMERIC;v_key TEXT;v_jobs TEXT[]:='{}';v_id BIGINT;v_pin BOOLEAN;v_distance FLOAT8;v_center FLOAT8[];v_stale BOOLEAN;v_time TIMESTAMPTZ;v_score INTEGER;v_reason TEXT;v_generation BIGINT;v_request JSONB;v_result JSONB;v_resources JSONB;
BEGIN
 PERFORM pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8);v:=edda_cache.service_policy();
 IF p_addresses IS NULL OR cardinality(p_addresses)>(v->>'background_job_slots')::integer OR coalesce(array_ndims(p_addresses),1)<>1 OR cardinality(p_addresses)<>(SELECT count(DISTINCT x) FROM unnest(p_addresses) x) THEN RAISE EXCEPTION 'background scope exceeds reserved slots';END IF;
 v_key:=encode(sha256(convert_to('cache-background:'||(v->>'commander_id'),'UTF8')),'hex');
 IF EXISTS(SELECT 1 FROM edda_cache.interest WHERE commander_id=v->>'commander_id' AND pending_generation IS NOT NULL) THEN
  PERFORM edda_ingestion.retain_interest_jobs(v_key,v_jobs);
  RETURN jsonb_build_object('status','reconciliation_required','job_ids',v_jobs,'count',0);
 END IF;
 IF cardinality(p_addresses)>0 THEN
  v_resources:=edda_cache.resource_requirement(0,NULL);
  IF v_resources->'allowed' IS DISTINCT FROM 'true'::jsonb THEN
   PERFORM edda_ingestion.retain_interest_jobs(v_key,v_jobs);
   RETURN jsonb_build_object('status','resource_deferred','resources',v_resources,'job_ids',v_jobs,'count',0);
  END IF;
 END IF;
 SELECT projection INTO v_interest FROM edda_cache.interest WHERE commander_id=v->>'commander_id';
 IF v_interest->'confirmed_position'<>'null'::jsonb THEN v_center:=ARRAY[(v_interest->'confirmed_position'->>'x')::float8,(v_interest->'confirmed_position'->>'y')::float8,(v_interest->'confirmed_position'->>'z')::float8];END IF;
 v_time:=edda_cache.safe_time(v_interest->>'observed_at');
 v_stale:=coalesce((v_interest->>'transport_gap')::boolean,true) OR v_time IS NULL OR v_time>clock_timestamp() OR v_time<clock_timestamp()-(v->>'stale_after_seconds')::integer*interval '1 second';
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
REVOKE ALL ON FUNCTION edda_cache.resource_requirement(BIGINT,TEXT),edda_cache.validate_resource_admission() FROM PUBLIC;
