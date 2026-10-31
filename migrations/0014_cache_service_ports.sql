-- Owner: edda-cache. The runtime gets closed cross-owner capabilities, not
-- owner-role membership, arbitrary guard installation or ingestion table writes.
CREATE FUNCTION edda_cache.service_policy() RETURNS JSONB LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$
DECLARE v JSONB;
BEGIN
 SELECT config INTO STRICT v FROM edda_cache.policy WHERE singleton;
 IF NOT(v ?& ARRAY['version','commander_id','max_scope_systems','max_job_bytes','max_job_bodies','max_reserved_bytes','background_job_slots','max_active_per_principal','max_active_global','max_pins','max_radius_ly','protected_radius_ly','demand_ttl_seconds','protection_ttl_seconds','minimum_normalizer_revision','stale_after_seconds','requests_per_minute','cooldown_seconds','allow_eviction'])
 OR jsonb_typeof(v->'version') IS DISTINCT FROM 'string' OR jsonb_typeof(v->'commander_id') IS DISTINCT FROM 'string'
 OR jsonb_typeof(v->'max_radius_ly') IS DISTINCT FROM 'number' OR jsonb_typeof(v->'protected_radius_ly') IS DISTINCT FROM 'number'
 OR EXISTS(SELECT 1 FROM unnest(ARRAY['max_scope_systems','max_job_bytes','max_job_bodies','max_reserved_bytes','background_job_slots','max_active_per_principal','max_active_global','max_pins','demand_ttl_seconds','protection_ttl_seconds','minimum_normalizer_revision','stale_after_seconds','requests_per_minute','cooldown_seconds']) k WHERE jsonb_typeof(v->k) IS DISTINCT FROM 'number' OR (v->k)::text!~'^[0-9]{1,20}$')
 THEN RAISE EXCEPTION 'service policy lacks typed finite limits';END IF;
 IF v->>'version' IS NULL OR v->>'version'!~'^[A-Za-z0-9_.-]{1,128}$' OR v->>'commander_id' IS NULL OR v->>'commander_id'!~'^[A-Za-z0-9_.:-]{1,128}$'
 OR (v->>'max_scope_systems')::integer NOT BETWEEN 1 AND 64 OR (v->>'max_job_bytes')::bigint NOT BETWEEN 1 AND 67108864 OR (v->>'max_job_bodies')::bigint NOT BETWEEN 1 AND 100000
 OR (v->>'max_reserved_bytes')::bigint NOT BETWEEN 1 AND 4294967296 OR (v->>'background_job_slots')::integer NOT BETWEEN 0 AND 64
 OR (v->>'max_job_bytes')::bigint*(v->>'background_job_slots')::integer>(v->>'max_reserved_bytes')::bigint
 OR (v->>'max_active_per_principal')::integer NOT BETWEEN 1 AND 64 OR (v->>'max_active_global')::integer NOT BETWEEN 1 AND 256
 OR (v->>'max_active_per_principal')::integer>(v->>'max_active_global')::integer OR (v->>'max_pins')::integer NOT BETWEEN 1 AND 4096
 OR (v->>'max_radius_ly')::float8 NOT BETWEEN 0 AND 1000 OR (v->>'protected_radius_ly')::float8 NOT BETWEEN 0 AND (v->>'max_radius_ly')::float8
 OR (v->>'demand_ttl_seconds')::integer NOT BETWEEN 1 AND 3600 OR (v->>'protection_ttl_seconds')::integer NOT BETWEEN 1 AND 300
 OR (v->>'minimum_normalizer_revision')::integer NOT BETWEEN 1 AND 65535 OR (v->>'stale_after_seconds')::integer NOT BETWEEN 1 AND 86400
 OR (v->>'requests_per_minute')::integer NOT BETWEEN 1 AND 120 OR (v->>'cooldown_seconds')::integer NOT BETWEEN 1 AND 3600 OR jsonb_typeof(v->'allow_eviction') IS DISTINCT FROM 'boolean'
 THEN RAISE EXCEPTION 'invalid finite service policy';END IF;
 RETURN v;
END $$;
CREATE FUNCTION edda_cache.safe_time(p TEXT) RETURNS TIMESTAMPTZ LANGUAGE plpgsql IMMUTABLE SET search_path=pg_catalog,pg_temp AS $$
BEGIN
 IF p IS NULL OR length(p)>64 OR p!~'^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}([.][0-9]{1,9})?(Z|[+-][0-9]{2}:[0-9]{2})$' THEN RETURN NULL;END IF;
 RETURN p::timestamptz;
 EXCEPTION WHEN invalid_datetime_format OR datetime_field_overflow THEN RETURN NULL;
END $$;
CREATE FUNCTION edda_cache.accept_interest(p JSONB) RETURNS JSONB LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE v_policy JSONB;v_previous JSONB;v_revision BIGINT;v_source NUMERIC;v_time TEXT;
BEGIN
 PERFORM pg_advisory_xact_lock(734781940);v_policy:=edda_cache.service_policy();
 IF p IS NULL OR jsonb_typeof(p)<>'object' OR pg_column_size(p)>16384 OR p->'schema_version' IS DISTINCT FROM '1'::jsonb
 OR NOT(p ?& ARRAY['schema_version','commander_id','source_generation','source_revision','confirmed_position','observed_at','received_at_unix','transport_gap'])
 OR EXISTS(SELECT 1 FROM jsonb_object_keys(p) k WHERE k<>ALL(ARRAY['schema_version','commander_id','source_generation','source_revision','confirmed_position','observed_at','received_at_unix','transport_gap']))
 OR p->>'commander_id' IS DISTINCT FROM v_policy->>'commander_id' OR p->>'source_generation' IS NULL OR p->>'source_generation'!~'^[a-fA-F0-9]{64}$'
 OR jsonb_typeof(p->'source_revision') IS DISTINCT FROM 'number' OR (p->'source_revision')::text!~'^[0-9]{1,20}$' OR jsonb_typeof(p->'transport_gap') IS DISTINCT FROM 'boolean'
 THEN RAISE EXCEPTION 'invalid scoped minimum interest';END IF;
 v_source:=(p->>'source_revision')::numeric;IF v_source>18446744073709551615 THEN RAISE EXCEPTION 'interest revision outside unsigned range';END IF;
 IF p->'confirmed_position'='null'::jsonb THEN
  IF p->'observed_at'<>'null'::jsonb OR p->'received_at_unix'<>'null'::jsonb THEN RAISE EXCEPTION 'unlocated interest has source times';END IF;
 ELSE
  IF jsonb_typeof(p->'confirmed_position') IS DISTINCT FROM 'object' OR NOT((p->'confirmed_position') ?& ARRAY['x','y','z'])
  OR EXISTS(SELECT 1 FROM jsonb_object_keys(p->'confirmed_position') k WHERE k<>ALL(ARRAY['x','y','z']))
  OR EXISTS(SELECT 1 FROM jsonb_each(p->'confirmed_position') e WHERE jsonb_typeof(e.value)<>'number' OR (e.value#>>'{}')::float8 NOT BETWEEN '-1.7976931348623157e308'::float8 AND '1.7976931348623157e308'::float8)
  THEN RAISE EXCEPTION 'invalid confirmed coordinates';END IF;
  IF p->'observed_at'<>'null'::jsonb THEN
   IF jsonb_typeof(p->'observed_at')<>'string' OR length(p->>'observed_at')>64 THEN RAISE EXCEPTION 'invalid bounded source time';END IF;
   IF edda_cache.safe_time(p->>'observed_at') IS NULL THEN p:=jsonb_set(p,'{observed_at}','null'::jsonb);END IF;
  END IF;
  IF p->'received_at_unix'<>'null'::jsonb AND (jsonb_typeof(p->'received_at_unix')<>'number' OR (p->'received_at_unix')::text!~'^[0-9]{1,20}$' OR (p->>'received_at_unix')::numeric>18446744073709551615) THEN RAISE EXCEPTION 'invalid receipt time';END IF;
 END IF;
 SELECT projection,revision INTO v_previous,v_revision FROM edda_cache.interest WHERE commander_id=v_policy->>'commander_id' FOR UPDATE;
 IF FOUND THEN
  IF v_previous->>'source_generation' IS DISTINCT FROM p->>'source_generation' AND v_previous->'confirmed_position'<>'null'::jsonb THEN RAISE EXCEPTION 'source generation changed; operator reconciliation required';END IF;
  IF v_previous->>'source_generation'=p->>'source_generation' THEN
   IF v_source<(v_previous->>'source_revision')::numeric THEN RETURN jsonb_build_object('changed',false,'stale_update',true);END IF;
   IF v_source=(v_previous->>'source_revision')::numeric THEN
    IF (v_previous->'confirmed_position',v_previous->'observed_at',v_previous->'received_at_unix') IS DISTINCT FROM (p->'confirmed_position',p->'observed_at',p->'received_at_unix') THEN RAISE EXCEPTION 'interest changed location/source time at same revision';END IF;
    IF p=v_previous THEN RETURN jsonb_build_object('changed',false,'stale_update',false,'interest_revision',v_revision);END IF;
   END IF;
   IF v_previous->'confirmed_position'<>'null'::jsonb AND p->'confirmed_position'='null'::jsonb THEN RAISE EXCEPTION 'confirmed interest cannot be erased in same generation';END IF;
  END IF;
 END IF;
 v_revision:=coalesce(v_revision,0)+1;
 INSERT INTO edda_cache.interest(commander_id,source_generation,source_revision,projection,revision) VALUES(p->>'commander_id',p->>'source_generation',v_source,p,v_revision)
 ON CONFLICT(commander_id) DO UPDATE SET source_generation=EXCLUDED.source_generation,source_revision=EXCLUDED.source_revision,projection=EXCLUDED.projection,revision=EXCLUDED.revision,updated_at=clock_timestamp();
 RETURN jsonb_build_object('changed',true,'interest_revision',v_revision,'position_known',p->'confirmed_position'<>'null'::jsonb);
END $$;

CREATE FUNCTION edda_cache.consume_rate(p_principal TEXT) RETURNS INTEGER LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE v_count INTEGER;
BEGIN
 IF p_principal IS NULL OR p_principal!~'^[A-Za-z0-9_.:-]{1,128}$' THEN RAISE EXCEPTION 'invalid authenticated principal';END IF;
 PERFORM pg_advisory_xact_lock(734781940);
 IF NOT EXISTS(SELECT 1 FROM edda_cache.principal_rate WHERE principal_id=p_principal) AND (SELECT count(*) FROM edda_cache.principal_rate)>=1024 THEN RAISE EXCEPTION 'principal rate capacity reached';END IF;
 INSERT INTO edda_cache.principal_rate(principal_id,requests) VALUES(p_principal,1) ON CONFLICT(principal_id) DO UPDATE SET
 requests=CASE WHEN edda_cache.principal_rate.window_started<=clock_timestamp()-interval '1 minute' THEN 1 ELSE least(edda_cache.principal_rate.requests+1,1000000) END,
 window_started=CASE WHEN edda_cache.principal_rate.window_started<=clock_timestamp()-interval '1 minute' THEN clock_timestamp() ELSE edda_cache.principal_rate.window_started END RETURNING requests INTO v_count;
 RETURN v_count;
END $$;

CREATE FUNCTION edda_cache.validate_demand() RETURNS TRIGGER LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE v JSONB;v_revision BIGINT;v_count BIGINT;v_bytes BIGINT;v_x FLOAT8;v_y FLOAT8;v_z FLOAT8;v_radius FLOAT8;v_needed BIGINT;
BEGIN
 PERFORM pg_advisory_xact_lock(734781940);v:=edda_cache.service_policy();SELECT revision INTO STRICT v_revision FROM edda_cache.policy WHERE singleton;
 -- Static wire/storage constraints apply to every row, including expired
 -- history. SQL NULL from a JSON null must never make validation unknown.
 IF NEW.id IS NULL OR NEW.id!~'^[a-fA-F0-9]{8}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{12}$'
 OR NEW.principal_id IS NULL OR NEW.principal_id!~'^[A-Za-z0-9_.:-]{1,128}$'
 OR NEW.request_hash IS NULL OR NEW.request_hash!~'^[a-fA-F0-9]{64}$'
 OR NEW.required_generation IS NULL OR NEW.required_generation<0
 OR NEW.request IS NULL OR jsonb_typeof(NEW.request) IS DISTINCT FROM 'object'
 OR pg_column_size(NEW.request)>16384 OR octet_length(NEW.request::text)>16384
 OR NEW.frozen_policy IS NULL OR jsonb_typeof(NEW.frozen_policy) IS DISTINCT FROM 'object'
 OR pg_column_size(NEW.frozen_policy)>16384 OR octet_length(NEW.frozen_policy::text)>16384
 OR NEW.systems IS NULL OR coalesce(array_ndims(NEW.systems),1)<>1 OR cardinality(NEW.systems)>64
 OR EXISTS(SELECT 1 FROM unnest(NEW.systems) a WHERE a IS NULL OR a NOT BETWEEN 0 AND 18446744073709551615)
 OR NEW.created_at IS NULL OR NEW.expires_at IS NULL OR NOT isfinite(NEW.created_at) OR NOT isfinite(NEW.expires_at)
 THEN RAISE EXCEPTION 'invalid bounded demand record';END IF;
 IF NOT(NEW.request ?& ARRAY['center','radius_ly','tier','query_fingerprint','idempotency_key'])
 OR EXISTS(SELECT 1 FROM jsonb_object_keys(NEW.request) k WHERE k<>ALL(ARRAY['center','radius_ly','tier','query_fingerprint','idempotency_key']))
 OR jsonb_typeof(NEW.request->'tier') IS DISTINCT FROM 'string' OR NEW.request->>'tier' NOT IN ('system_coordinates','body_details','body_materials')
 OR jsonb_typeof(NEW.request->'query_fingerprint') IS DISTINCT FROM 'string' OR NEW.request->>'query_fingerprint'!~'^[a-fA-F0-9]{64}$'
 OR jsonb_typeof(NEW.request->'idempotency_key') IS DISTINCT FROM 'string' OR NEW.request->>'idempotency_key'!~'^[A-Za-z0-9_.:-]{16,128}$'
 OR jsonb_typeof(NEW.request->'radius_ly') IS DISTINCT FROM 'number'
 THEN RAISE EXCEPTION 'invalid typed demand request';END IF;
 IF jsonb_typeof(NEW.request->'center') IS DISTINCT FROM 'object' OR NOT((NEW.request->'center') ?& ARRAY['x','y','z'])
 OR EXISTS(SELECT 1 FROM jsonb_object_keys(NEW.request->'center') k WHERE k<>ALL(ARRAY['x','y','z']))
 OR EXISTS(SELECT 1 FROM jsonb_each(NEW.request->'center') e WHERE jsonb_typeof(e.value) IS DISTINCT FROM 'number')
 THEN RAISE EXCEPTION 'invalid demand center';END IF;
 IF TG_OP='INSERT' THEN
  IF NEW.state IS DISTINCT FROM 'active' OR NEW.expires_at<=clock_timestamp() THEN RAISE EXCEPTION 'new demand must be active and unexpired';END IF;
  IF NEW.created_at<clock_timestamp()-interval '1 second' OR NEW.created_at>clock_timestamp()+interval '1 second' THEN RAISE EXCEPTION 'demand creation time is not current';END IF;
  IF (SELECT count(*) FROM edda_cache.demand)>=8192 THEN RAISE EXCEPTION 'demand history capacity reached';END IF;
 ELSE
  IF (NEW.id,NEW.principal_id,NEW.request,NEW.request_hash,NEW.policy_revision,NEW.required_generation,NEW.frozen_policy,NEW.reserved_bytes,NEW.created_at,NEW.expires_at)
   IS DISTINCT FROM (OLD.id,OLD.principal_id,OLD.request,OLD.request_hash,OLD.policy_revision,OLD.required_generation,OLD.frozen_policy,OLD.reserved_bytes,OLD.created_at,OLD.expires_at)
   AND NOT pg_has_role(session_user,'pg_database_owner','MEMBER')
   AND NOT (SELECT rolsuper FROM pg_roles WHERE rolname=session_user)
   THEN RAISE EXCEPTION 'frozen demand metadata cannot be changed';END IF;
  IF OLD.state='expired' AND NEW.state='active' THEN RAISE EXCEPTION 'expired demand cannot be reactivated';END IF;
  IF cardinality(OLD.systems)>0 AND NEW.systems IS DISTINCT FROM OLD.systems THEN RAISE EXCEPTION 'admitted system scope is frozen';END IF;
 END IF;
 -- Existing valid history can expire without reinterpreting its old policy.
 IF TG_OP='UPDATE' AND NEW.state='expired' THEN RETURN NEW;END IF;
 IF NEW.policy_revision<>v_revision OR NEW.frozen_policy<>v
 OR NEW.expires_at>NEW.created_at+(v->>'demand_ttl_seconds')::integer*interval '1 second'+interval '1 second'
 THEN RAISE EXCEPTION 'invalid frozen demand scope/policy';END IF;
 v_x:=(NEW.request->'center'->>'x')::float8;v_y:=(NEW.request->'center'->>'y')::float8;v_z:=(NEW.request->'center'->>'z')::float8;v_radius:=(NEW.request->>'radius_ly')::float8;
 IF v_radius IS NULL OR v_radius NOT BETWEEN 0 AND (v->>'max_radius_ly')::float8 OR abs(v_x)>'1.7976931348623157e308'::float8 OR abs(v_y)>'1.7976931348623157e308'::float8 OR abs(v_z)>'1.7976931348623157e308'::float8
 OR cardinality(NEW.systems)>(v->>'max_scope_systems')::integer OR EXISTS(SELECT 1 FROM unnest(NEW.systems) a WHERE a IS NULL OR a NOT BETWEEN 0 AND 18446744073709551615)
 THEN RAISE EXCEPTION 'demand exceeds radius/system bound';END IF;
 IF TG_OP='INSERT' OR NEW.systems IS DISTINCT FROM OLD.systems THEN
  IF EXISTS(SELECT 1 FROM unnest(NEW.systems) a WHERE NOT EXISTS(SELECT 1 FROM edda_catalog.system_catalog s JOIN edda_catalog.system_positions p ON p.system_id=s.id WHERE s.system_address=a AND public.cube(ARRAY[p.x_ly,p.y_ly,p.z_ly]) OPERATOR(public.<->) public.cube(ARRAY[v_x,v_y,v_z])<=v_radius)) THEN RAISE EXCEPTION 'demand scope is not public evidence in requested sphere';END IF;
 END IF;
 v_needed:=(v->>'max_job_bytes')::bigint*CASE WHEN cardinality(NEW.systems)=0 THEN (v->>'max_scope_systems')::integer ELSE cardinality(NEW.systems) END;
 IF NEW.reserved_bytes<v_needed OR NEW.reserved_bytes>(v->>'max_reserved_bytes')::bigint THEN RAISE EXCEPTION 'demand reservation underestimates bounded work';END IF;
 IF NEW.expires_at>clock_timestamp() THEN
  SELECT count(*),coalesce(sum(reserved_bytes),0)::bigint INTO v_count,v_bytes FROM edda_cache.demand WHERE id<>NEW.id AND state='active' AND expires_at>clock_timestamp();
  IF v_count>=(v->>'max_active_global')::integer OR v_bytes+NEW.reserved_bytes+(v->>'max_job_bytes')::bigint*(v->>'background_job_slots')::integer>(v->>'max_reserved_bytes')::bigint
  OR (SELECT count(*) FROM edda_cache.demand WHERE id<>NEW.id AND principal_id=NEW.principal_id AND state='active' AND expires_at>clock_timestamp())>=(v->>'max_active_per_principal')::integer
  THEN RAISE EXCEPTION 'global/principal work budget exhausted';END IF;
 END IF;RETURN NEW;
END $$;
CREATE TRIGGER validate_demand BEFORE INSERT OR UPDATE ON edda_cache.demand FOR EACH ROW EXECUTE FUNCTION edda_cache.validate_demand();

CREATE FUNCTION edda_cache.validate_demand_key() RETURNS TRIGGER LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
BEGIN
 PERFORM pg_advisory_xact_lock(734781940);
 IF (SELECT principal_id FROM edda_cache.demand WHERE id=NEW.demand_id) IS DISTINCT FROM NEW.principal_id THEN RAISE EXCEPTION 'idempotency key is outside demand principal';END IF;
 IF (SELECT count(*) FROM edda_cache.demand_key)>=32768 OR (SELECT count(*) FROM edda_cache.demand_key WHERE demand_id=NEW.demand_id)>=128 THEN RAISE EXCEPTION 'bounded idempotency history capacity reached';END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER validate_demand_key BEFORE INSERT ON edda_cache.demand_key FOR EACH ROW EXECUTE FUNCTION edda_cache.validate_demand_key();

CREATE FUNCTION edda_cache.evicted_gap(p_address NUMERIC,p_tier TEXT,p_revision INTEGER) RETURNS BOOLEAN LANGUAGE sql VOLATILE SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$
 SELECT coalesce(bool_or(c.status='evicted'),false) AND NOT coalesce(bool_or(c.status IN ('partial','complete')),false)
 FROM edda_catalog.system_catalog s JOIN edda_catalog.source_system_coverage c ON c.system_id=s.id JOIN edda_catalog.source_artifact a USING(artifact_key)
 LEFT JOIN edda_catalog.source_projection_activation v ON v.provider=a.provider AND v.source_snapshot_key=a.source_snapshot_key AND v.system_id=s.id AND v.family=CASE WHEN c.tier='system_coordinates' THEN 'system' ELSE 'body' END
 WHERE s.system_address=p_address AND c.tier=p_tier AND a.normalizer_revision>=p_revision AND (v.active_revision IS NULL OR v.active_revision=a.normalizer_revision)
$$;
CREATE FUNCTION edda_cache.queue_demand_work(p_id UUID,p_address NUMERIC) RETURNS JSONB LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE v edda_cache.demand%ROWTYPE;v_policy JSONB;v_revision BIGINT;v_generation BIGINT;v_request JSONB;v_result JSONB;v_job TEXT;v_state TEXT;
BEGIN
 PERFORM pg_advisory_xact_lock(734781940);v_policy:=edda_cache.service_policy();SELECT revision INTO STRICT v_revision FROM edda_cache.policy WHERE singleton;
 SELECT * INTO STRICT v FROM edda_cache.demand WHERE id=p_id::text FOR UPDATE;
 IF v.state<>'active' OR v.expires_at<=clock_timestamp() OR v.policy_revision<>v_revision OR v.frozen_policy<>v_policy OR p_address IS NULL OR NOT(p_address=ANY(v.systems)) THEN RAISE EXCEPTION 'demand scope expired/changed/unavailable';END IF;
 v_generation:=v.required_generation;
 IF edda_cache.evicted_gap(p_address,v.request->>'tier',(v_policy->>'minimum_normalizer_revision')::integer) THEN SELECT greatest(v_generation,generation) INTO v_generation FROM edda_catalog.catalog_state WHERE singleton;END IF;
 SELECT job_id INTO v_job FROM edda_cache.demand_work WHERE demand_id=v.id AND system_address=p_address;
 IF v_job IS NOT NULL AND v_generation=v.required_generation THEN
  SELECT state INTO v_state FROM edda_ingestion.work_states(ARRAY[v_job]);
  RETURN jsonb_build_object('job_id',v_job,'work_state',v_state,'status','coalesced');
 END IF;
 v_request:=jsonb_build_object('systems',jsonb_build_array(p_address::text),'tier',v.request->>'tier','priority',0,'reasons',jsonb_build_array('explicit_demand'),'policy_version',v_policy->>'version','required_generation',v_generation,'required_revision',(v_policy->>'minimum_normalizer_revision')::integer,'required_observed_after',NULL,'retry_seconds',3600,'max_attempts',3,'max_bytes',(v_policy->>'max_job_bytes')::bigint,'max_bodies',(v_policy->>'max_job_bodies')::bigint);
 v_result:=edda_ingestion.enqueue_interest(v_request,encode(sha256(convert_to('cache-demand:'||v.id,'UTF8')),'hex'),90,v.expires_at);
 INSERT INTO edda_cache.demand_work VALUES(v.id,v_result->>'job_id',p_address) ON CONFLICT(demand_id,system_address) DO NOTHING;
 RETURN v_result;
END $$;
CREATE FUNCTION edda_cache.withdraw_demand_interests(p_ids TEXT[]) RETURNS VOID LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$
DECLARE v_keys TEXT[];
BEGIN
 IF p_ids IS NULL OR cardinality(p_ids)>256 OR coalesce(array_ndims(p_ids),1)<>1 OR EXISTS(SELECT 1 FROM unnest(p_ids) x WHERE x IS NULL OR x!~'^[a-fA-F0-9-]{36}$') THEN RAISE EXCEPTION 'invalid bounded demand references';END IF;
 SELECT coalesce(array_agg(encode(sha256(convert_to('cache-demand:'||x,'UTF8')),'hex')),'{}'::text[]) INTO v_keys FROM unnest(p_ids) x;
 PERFORM edda_ingestion.withdraw_interests(v_keys);
END $$;

CREATE FUNCTION edda_cache.set_background_work(p_addresses NUMERIC[]) RETURNS JSONB LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE v JSONB;v_interest JSONB;v_address NUMERIC;v_key TEXT;v_jobs TEXT[]:='{}';v_id BIGINT;v_pin BOOLEAN;v_distance FLOAT8;v_center FLOAT8[];v_stale BOOLEAN;v_time TIMESTAMPTZ;v_score INTEGER;v_reason TEXT;v_generation BIGINT;v_request JSONB;v_result JSONB;
BEGIN
 PERFORM pg_advisory_xact_lock(734781940);v:=edda_cache.service_policy();
 IF p_addresses IS NULL OR cardinality(p_addresses)>(v->>'background_job_slots')::integer OR coalesce(array_ndims(p_addresses),1)<>1 OR cardinality(p_addresses)<>(SELECT count(DISTINCT x) FROM unnest(p_addresses) x) THEN RAISE EXCEPTION 'background scope exceeds reserved slots';END IF;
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

CREATE FUNCTION edda_cache.refresh_protection() RETURNS JSONB LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' SET TimeZone='UTC' AS $$
DECLARE v JSONB;v_interest JSONB;v_center FLOAT8[];v_pins BIGINT[];v_near BIGINT[];v_leases BIGINT[];v_ids BIGINT[];v_reasons TEXT[];v_generation BIGINT;v_guard JSONB;v_snapshot JSONB;
BEGIN
 PERFORM pg_advisory_xact_lock(734781940);v:=edda_cache.service_policy();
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
 RETURN jsonb_build_object('protection_revision',v_snapshot->'revision','catalog_generation',v_generation,'guarded_systems',cardinality(v_ids),'pinned_systems',cardinality(v_pins),'commander_protected_systems',cardinality(v_near),'active_lease_systems',cardinality(v_leases),'valid_until',v_snapshot->'valid_until');
END $$;
CREATE FUNCTION edda_cache.execute_saved_plan(p_id UUID,p_generation BIGINT) RETURNS JSONB LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE v JSONB;
BEGIN
 PERFORM pg_advisory_xact_lock(734781940);v:=edda_cache.service_policy();IF NOT(v->>'allow_eviction')::boolean THEN RAISE EXCEPTION 'cache eviction is disabled by policy';END IF;
 RETURN edda_retention.execute_eviction(p_id,p_generation);
END $$;

CREATE TRIGGER invalidate_interest_guards AFTER INSERT OR UPDATE OR DELETE ON edda_cache.interest FOR EACH ROW EXECUTE FUNCTION edda_retention.invalidate_guard_trigger();
CREATE TRIGGER invalidate_pin_guards AFTER INSERT OR UPDATE OR DELETE ON edda_cache.pin FOR EACH ROW EXECUTE FUNCTION edda_retention.invalidate_guard_trigger();
CREATE TRIGGER invalidate_policy_guards AFTER INSERT OR UPDATE OR DELETE ON edda_cache.policy FOR EACH ROW EXECUTE FUNCTION edda_retention.invalidate_guard_trigger();
ALTER TABLE edda_cache.interest ENABLE ROW LEVEL SECURITY;
CREATE POLICY configured_commander_only ON edda_cache.interest USING(commander_id=(SELECT config->>'commander_id' FROM edda_cache.policy WHERE singleton));
REVOKE ALL ON ALL FUNCTIONS IN SCHEMA edda_cache FROM PUBLIC;
