-- Owner: edda-cache. Explicit operator reconciliation; runtime polling cannot
-- change an established generation or erase confirmed location evidence.
CREATE TABLE edda_cache.interest_reconciliation (
 id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
 commander_id TEXT NOT NULL,
 policy_revision BIGINT NOT NULL CHECK(policy_revision>0),
 previous_interest_revision BIGINT NOT NULL CHECK(previous_interest_revision>0),
 adopted_interest_revision BIGINT NOT NULL CHECK(adopted_interest_revision=previous_interest_revision+1),
 previous_projection JSONB NOT NULL CHECK(pg_column_size(previous_projection)<=16384),
 adopted_projection JSONB NOT NULL CHECK(pg_column_size(adopted_projection)<=16384),
 actor TEXT NOT NULL CHECK(actor~'^[A-Za-z0-9_.-]{1,128}$'),
 reason TEXT NOT NULL CHECK(reason~'^[A-Za-z0-9_.-]{1,64}$'),
 operator_login TEXT NOT NULL,
 reconciled_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
REVOKE ALL ON edda_cache.interest_reconciliation FROM PUBLIC;
REVOKE ALL ON SEQUENCE edda_cache.interest_reconciliation_id_seq FROM PUBLIC;

-- Both ingress paths share one bounded minimum-DTO validator. Invalid source
-- time remains unknown, matching ordinary interest ingestion behavior.
CREATE FUNCTION edda_cache.checked_interest(p JSONB,p_commander TEXT) RETURNS JSONB
LANGUAGE plpgsql IMMUTABLE SET search_path=pg_catalog,pg_temp AS $$
DECLARE v_source NUMERIC;
BEGIN
 IF p IS NULL OR jsonb_typeof(p)<>'object' OR pg_column_size(p)>16384 OR octet_length(p::text)>16384
 OR (p->'schema_version')::text IS DISTINCT FROM '1'
 OR NOT(p ?& ARRAY['schema_version','commander_id','source_generation','source_revision','confirmed_position','observed_at','received_at_unix','transport_gap'])
 OR EXISTS(SELECT 1 FROM jsonb_object_keys(p) k WHERE k<>ALL(ARRAY['schema_version','commander_id','source_generation','source_revision','confirmed_position','observed_at','received_at_unix','transport_gap']))
 OR jsonb_typeof(p->'commander_id') IS DISTINCT FROM 'string' OR jsonb_typeof(p->'source_generation') IS DISTINCT FROM 'string'
 OR p->>'commander_id' IS DISTINCT FROM p_commander OR p->>'source_generation' IS NULL OR p->>'source_generation'!~'^[a-fA-F0-9]{64}$'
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
 RETURN p;
END $$;

CREATE OR REPLACE FUNCTION edda_cache.accept_interest(p JSONB) RETURNS JSONB LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE v_policy JSONB;v_previous JSONB;v_revision BIGINT;v_source NUMERIC;
BEGIN
 PERFORM pg_advisory_xact_lock(734781940);v_policy:=edda_cache.service_policy();
 p:=edda_cache.checked_interest(p,v_policy->>'commander_id');v_source:=(p->>'source_revision')::numeric;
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

CREATE FUNCTION edda_cache.reconcile_interest(p_projection JSONB,p_policy_revision BIGINT,p_interest_revision BIGINT,p_previous_generation TEXT,p_adopted_generation TEXT,p_actor TEXT,p_reason TEXT) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE v_policy JSONB;v_revision BIGINT;v_previous edda_cache.interest%ROWTYPE;v_projection JSONB;v_id BIGINT;v_next BIGINT;
BEGIN
 IF p_policy_revision IS NULL OR p_policy_revision<1 OR p_interest_revision IS NULL OR p_interest_revision<1
 OR p_previous_generation IS NULL OR p_previous_generation!~'^[a-fA-F0-9]{64}$'
 OR p_adopted_generation IS NULL OR p_adopted_generation!~'^[a-fA-F0-9]{64}$'
 OR p_previous_generation=p_adopted_generation OR p_actor IS NULL OR p_actor!~'^[A-Za-z0-9_.-]{1,128}$'
 OR p_reason IS NULL OR p_reason!~'^[A-Za-z0-9_.-]{1,64}$'
 THEN RAISE EXCEPTION 'invalid bounded interest reconciliation';END IF;
 PERFORM pg_advisory_xact_lock(734781940);
 v_policy:=edda_cache.service_policy();
 SELECT revision INTO STRICT v_revision FROM edda_cache.policy WHERE singleton FOR UPDATE;
 IF v_revision<>p_policy_revision THEN RAISE EXCEPTION 'cache policy changed; re-read before reconciliation';END IF;
 SELECT * INTO STRICT v_previous FROM edda_cache.interest WHERE commander_id=v_policy->>'commander_id' FOR UPDATE;
 IF v_previous.revision<>p_interest_revision OR v_previous.source_generation<>p_previous_generation THEN RAISE EXCEPTION 'interest changed; re-read before reconciliation';END IF;
 v_projection:=edda_cache.checked_interest(p_projection,v_policy->>'commander_id');
 IF v_projection->>'source_generation' IS DISTINCT FROM p_adopted_generation THEN RAISE EXCEPTION 'new generation does not match reviewed projection';END IF;
 IF v_previous.projection->'confirmed_position'<>'null'::jsonb AND v_projection->'confirmed_position'='null'::jsonb THEN RAISE EXCEPTION 'generation adoption cannot erase confirmed location';END IF;
 IF (SELECT count(*) FROM edda_cache.interest_reconciliation)>=4096 THEN RAISE EXCEPTION 'interest reconciliation audit capacity reached';END IF;
 v_next:=v_previous.revision+1;
 INSERT INTO edda_cache.interest_reconciliation(commander_id,policy_revision,previous_interest_revision,adopted_interest_revision,previous_projection,adopted_projection,actor,reason,operator_login)
 VALUES(v_previous.commander_id,v_revision,v_previous.revision,v_next,v_previous.projection,v_projection,p_actor,p_reason,session_user) RETURNING id INTO v_id;
 -- The existing interest trigger invalidates guards in this same transaction.
 UPDATE edda_cache.interest SET source_generation=v_projection->>'source_generation',source_revision=(v_projection->>'source_revision')::numeric,
 projection=v_projection,revision=v_next,updated_at=clock_timestamp() WHERE commander_id=v_previous.commander_id;
 RETURN jsonb_build_object('status','adopted','audit_id',v_id,'policy_revision',v_revision,'interest_revision',v_next,
 'previous_generation',p_previous_generation,'adopted_generation',p_adopted_generation,'position_known',v_projection->'confirmed_position'<>'null'::jsonb);
END $$;
REVOKE ALL ON FUNCTION edda_cache.checked_interest(jsonb,text) FROM PUBLIC;
REVOKE ALL ON FUNCTION edda_cache.reconcile_interest(jsonb,bigint,bigint,text,text,text,text) FROM PUBLIC;
