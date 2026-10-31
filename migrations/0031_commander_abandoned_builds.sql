-- Explicit operator abort retains every generation identity and checkpoint
-- proof. Only a building generation's derived resident payload is discarded.
ALTER TABLE edda_commander.generation DROP CONSTRAINT generation_state_check;
ALTER TABLE edda_commander.generation ADD CONSTRAINT generation_state_check CHECK(state IN('building','active','retired','aborted'));
ALTER TABLE edda_commander.checkpoint DROP CONSTRAINT checkpoint_payload_state_check;
ALTER TABLE edda_commander.checkpoint ADD CONSTRAINT checkpoint_payload_state_check CHECK(payload_state IN('resident','pruned','aborted'));
ALTER TABLE edda_commander.checkpoint DROP CONSTRAINT checkpoint_payload_shape;
ALTER TABLE edda_commander.checkpoint ADD CONSTRAINT checkpoint_payload_shape CHECK((payload_state='resident' AND state_bytes IS NOT NULL AND octet_length(state_bytes) BETWEEN 2 AND 1048576) OR (payload_state IN('pruned','aborted') AND state_bytes IS NULL));
CREATE OR REPLACE FUNCTION edda_commander.generation_usage() RETURNS JSONB
LANGUAGE sql STABLE SET search_path=pg_catalog,pg_temp AS $$
 SELECT jsonb_build_object('total_metadata',count(*),'resident_generations',count(*) FILTER(WHERE g.state IN('active','building') OR c.payload_state='resident'),'pruned_checkpoints',count(*) FILTER(WHERE c.payload_state='pruned'),'aborted_generations',count(*) FILTER(WHERE g.state='aborted'),'resident_payload_bytes',coalesce(sum(octet_length(c.state_bytes)) FILTER(WHERE c.payload_state='resident'),0))
 FROM edda_commander.generation g LEFT JOIN edda_commander.checkpoint c ON c.generation_id=g.id
$$;
CREATE OR REPLACE FUNCTION edda_commander.generation_validate_transition() RETURNS TRIGGER
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
BEGIN
 PERFORM pg_advisory_xact_lock(734781943::int8);
 IF (NEW.id,NEW.parser_version,NEW.reducer_version,NEW.created_at) IS DISTINCT FROM (OLD.id,OLD.parser_version,OLD.reducer_version,OLD.created_at) OR (OLD.state IN('retired','aborted') AND NEW.state<>OLD.state) OR (OLD.state='active' AND NEW.state NOT IN('active','retired')) OR (OLD.state='building' AND NEW.state NOT IN('building','active','aborted')) THEN RAISE EXCEPTION 'generation identity/version or terminal state is immutable';END IF;
 IF NEW.state='aborted' AND OLD.state='building' THEN
  PERFORM edda_commander.generation_assert_operator();
  IF EXISTS(SELECT 1 FROM edda_commander.progress WHERE active_generation=NEW.id) OR EXISTS(SELECT 1 FROM edda_commander.api_authority WHERE generation_id=NEW.id) OR EXISTS(SELECT 1 FROM edda_commander.physical_rebind WHERE intent->'previous'->>'generation_id'=NEW.id::text OR intent->'next'->>'generation_id'=NEW.id::text) THEN RAISE EXCEPTION 'active or referenced generation cannot be aborted';END IF;
 END IF;
 IF NEW.state='active' AND NOT EXISTS(SELECT 1 FROM edda_commander.checkpoint WHERE generation_id=NEW.id AND payload_state='resident' AND state_bytes IS NOT NULL) THEN RAISE EXCEPTION 'active generation requires a resident checkpoint';END IF;
 RETURN NEW;
END $$;
CREATE OR REPLACE FUNCTION edda_commander.checkpoint_payload_transition() RETURNS TRIGGER
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
DECLARE state TEXT;u JSONB;p JSONB;
BEGIN
 PERFORM pg_advisory_xact_lock(734781943::int8);
 IF TG_OP='UPDATE' AND NEW.generation_id IS DISTINCT FROM OLD.generation_id THEN RAISE EXCEPTION 'checkpoint identity cannot be moved';END IF;
 SELECT g.state INTO STRICT state FROM edda_commander.generation g WHERE g.id=NEW.generation_id;
 IF NEW.payload_state IN('pruned','aborted') THEN
  IF NEW.payload_state='aborted' THEN PERFORM edda_commander.generation_assert_operator();END IF;
  IF TG_OP<>'UPDATE' OR (NEW.payload_state='pruned' AND state<>'retired') OR (NEW.payload_state='aborted' AND state<>'aborted') OR OLD.payload_state NOT IN('resident',NEW.payload_state) OR NEW.state_bytes IS NOT NULL OR EXISTS(SELECT 1 FROM edda_commander.progress WHERE active_generation=NEW.generation_id) OR EXISTS(SELECT 1 FROM edda_commander.api_authority WHERE generation_id=NEW.generation_id) OR EXISTS(SELECT 1 FROM edda_commander.physical_rebind WHERE intent->'previous'->>'generation_id'=NEW.generation_id::text OR intent->'next'->>'generation_id'=NEW.generation_id::text) THEN RAISE EXCEPTION 'checkpoint payload is protected or terminal state differs';END IF;
  IF (NEW.generation_id,NEW.processed_through,NEW.prefix_sha256,NEW.state_sha256,NEW.confirmed_position,NEW.observed_at,NEW.received_at_unix,NEW.updated_at,NEW.state_bytes_length) IS DISTINCT FROM (OLD.generation_id,OLD.processed_through,OLD.prefix_sha256,OLD.state_sha256,OLD.confirmed_position,OLD.observed_at,OLD.received_at_unix,OLD.updated_at,OLD.state_bytes_length) THEN RAISE EXCEPTION 'discarding derived payload cannot alter checkpoint metadata';END IF;
 ELSE
  IF state='aborted' OR NEW.state_bytes IS NULL OR (TG_OP='UPDATE' AND OLD.payload_state IN('pruned','aborted')) THEN RAISE EXCEPTION 'terminal identities are not reusable builds';END IF;
  IF TG_OP='UPDATE' AND state='retired' AND NEW IS DISTINCT FROM OLD THEN RAISE EXCEPTION 'retired checkpoint state cannot be rewritten';END IF;
  NEW.state_bytes_length:=octet_length(NEW.state_bytes);
  IF TG_OP='INSERT' AND state='retired' THEN
   p:=edda_commander.generation_policy();u:=edda_commander.generation_usage();
   IF (u->>'resident_generations')::integer>=(p->>'resident_limit')::integer THEN RAISE EXCEPTION 'resident checkpoint capacity reached';END IF;
  END IF;
 END IF;
 RETURN NEW;
END $$;
CREATE FUNCTION edda_commander.generation_finish_abort() RETURNS TRIGGER
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
BEGIN
 IF OLD.state='building' AND NEW.state='aborted' THEN
  UPDATE edda_commander.checkpoint SET state_bytes=NULL,payload_state='aborted' WHERE generation_id=NEW.id;
 END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER generation_abort_payload AFTER UPDATE ON edda_commander.generation FOR EACH ROW EXECUTE FUNCTION edda_commander.generation_finish_abort();
CREATE FUNCTION edda_commander.generation_abort_plan_inner(p_ids JSONB,p_allow_aborted BOOLEAN) RETURNS JSONB
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
DECLARE v JSONB;n INTEGER;g edda_commander.generation%ROWTYPE;c edda_commander.checkpoint%ROWTYPE;has_checkpoint BOOLEAN;items JSONB:='[]'::jsonb;proof JSONB;body JSONB;expected_prefix TEXT;
BEGIN
 PERFORM edda_commander.generation_assert_operator();
 IF p_ids IS NULL OR jsonb_typeof(p_ids) IS DISTINCT FROM 'array' OR jsonb_array_length(p_ids) NOT BETWEEN 1 AND 3 OR octet_length(p_ids::text)>512 OR p_allow_aborted IS NULL THEN RAISE EXCEPTION 'bounded generation abort candidates required';END IF;
 FOR v IN SELECT value FROM jsonb_array_elements(p_ids) LOOP IF jsonb_typeof(v) IS DISTINCT FROM 'string' OR v#>>'{}'!~'^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$' OR v#>>'{}'='00000000-0000-0000-0000-000000000000' THEN RAISE EXCEPTION 'invalid generation candidate identity';END IF;END LOOP;
 SELECT count(DISTINCT value) INTO n FROM jsonb_array_elements(p_ids);IF n<>jsonb_array_length(p_ids) THEN RAISE EXCEPTION 'duplicate generation candidate';END IF;
 FOR g IN SELECT * FROM edda_commander.generation WHERE id IN(SELECT (value#>>'{}')::uuid FROM jsonb_array_elements(p_ids)) ORDER BY id FOR UPDATE LOOP
  IF (g.state<>'building' AND NOT(p_allow_aborted AND g.state='aborted')) OR EXISTS(SELECT 1 FROM edda_commander.progress WHERE active_generation=g.id) OR EXISTS(SELECT 1 FROM edda_commander.api_authority WHERE generation_id=g.id) OR EXISTS(SELECT 1 FROM edda_commander.physical_rebind WHERE intent->'previous'->>'generation_id'=g.id::text OR intent->'next'->>'generation_id'=g.id::text) THEN RAISE EXCEPTION 'generation is not an unreferenced abandoned build';END IF;
  SELECT * INTO c FROM edda_commander.checkpoint WHERE generation_id=g.id FOR UPDATE;has_checkpoint:=FOUND;proof:='null'::jsonb;
  IF has_checkpoint THEN
   expected_prefix:=CASE WHEN c.processed_through=0 THEN repeat('0',64) ELSE (SELECT prefix_sha256 FROM edda_commander.raw_index WHERE source_sequence=c.processed_through) END;
   IF expected_prefix IS DISTINCT FROM c.prefix_sha256 OR c.processed_through>(SELECT received_through FROM edda_commander.progress WHERE singleton) OR c.state_bytes_length>(SELECT max_checkpoint_bytes FROM edda_commander.profile WHERE singleton) OR (g.state='building' AND (c.payload_state<>'resident' OR c.state_bytes IS NULL OR c.state_sha256<>encode(sha256(c.state_bytes),'hex') OR c.state_bytes_length<>octet_length(c.state_bytes))) OR (g.state='aborted' AND (c.payload_state<>'aborted' OR c.state_bytes IS NOT NULL)) THEN RAISE EXCEPTION 'abandoned build checkpoint/prefix proof differs';END IF;
   proof:=jsonb_build_object('processed_through',c.processed_through::text,'prefix_sha256',c.prefix_sha256,'state_sha256',c.state_sha256,'payload_bytes',c.state_bytes_length);
  END IF;
  items:=items||jsonb_build_array(jsonb_build_object('generation_id',g.id,'parser_version',g.parser_version,'reducer_version',g.reducer_version,'checkpoint',proof));
 END LOOP;
 IF jsonb_array_length(items)<>n THEN RAISE EXCEPTION 'generation candidate is missing';END IF;
 body:=jsonb_build_object('version',1,'fence',edda_commander.generation_fence(),'candidates',items);
 RETURN body||jsonb_build_object('sha256',encode(sha256(convert_to(body::text,'UTF8')),'hex'));
END $$;
CREATE FUNCTION edda_commander.generation_abort_plan(p_ids JSONB) RETURNS JSONB
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$ BEGIN RETURN edda_commander.generation_abort_plan_inner(p_ids,false);END $$;
CREATE FUNCTION edda_commander.generation_abort(p_plan JSONB) RETURNS JSONB
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
DECLARE ids JSONB;actual JSONB;n INTEGER;bytes BIGINT;
BEGIN
 PERFORM edda_commander.generation_assert_operator();
 IF p_plan IS NULL OR jsonb_typeof(p_plan) IS DISTINCT FROM 'object' OR octet_length(p_plan::text)>16384 OR NOT(p_plan ?& ARRAY['version','fence','candidates','sha256']) OR (p_plan-ARRAY['version','fence','candidates','sha256'])<>'{}'::jsonb OR jsonb_typeof(p_plan->'version') IS DISTINCT FROM 'number' OR p_plan->>'version' IS DISTINCT FROM '1' OR jsonb_typeof(p_plan->'candidates') IS DISTINCT FROM 'array' OR jsonb_array_length(p_plan->'candidates') NOT BETWEEN 1 AND 3 THEN RAISE EXCEPTION 'invalid bounded generation abort plan';END IF;
 SELECT jsonb_agg(value->'generation_id') INTO ids FROM jsonb_array_elements(p_plan->'candidates');actual:=edda_commander.generation_abort_plan_inner(ids,true);
 IF actual IS DISTINCT FROM p_plan THEN RAISE EXCEPTION 'generation abort plan authority/policy/checkpoint CAS changed';END IF;
 SELECT count(*),coalesce(sum(c.state_bytes_length),0) INTO n,bytes FROM edda_commander.generation g LEFT JOIN edda_commander.checkpoint c ON c.generation_id=g.id WHERE g.id IN(SELECT (value#>>'{}')::uuid FROM jsonb_array_elements(ids)) AND g.state='building';
 UPDATE edda_commander.generation SET state='aborted' WHERE id IN(SELECT (value#>>'{}')::uuid FROM jsonb_array_elements(ids)) AND state='building';
 RETURN jsonb_build_object('status',CASE WHEN n=0 THEN 'coalesced' ELSE 'aborted' END,'newly_aborted',n,'logical_payload_bytes',bytes,'physical_reclamation_estimate',NULL,'generation_identities_deleted',false,'raw_records_deleted',false);
END $$;
CREATE OR REPLACE FUNCTION edda_commander.save_checkpoint(p_generation UUID,p_previous NUMERIC,p_through NUMERIC,p_prefix TEXT,p_state BYTEA,p_interest JSONB,p_parser INTEGER,p_reducer INTEGER) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
BEGIN
 PERFORM pg_advisory_xact_lock(734781943::int8);
 IF EXISTS(SELECT 1 FROM edda_commander.api_authority) AND NOT edda_commander.operator() THEN PERFORM edda_commander.require_writer_session();END IF;
 IF EXISTS(SELECT 1 FROM edda_commander.generation WHERE id=p_generation AND state='aborted') THEN RAISE EXCEPTION 'aborted generation is not writable';END IF;
 RETURN edda_commander.save_checkpoint_unchecked(p_generation,p_previous,p_through,p_prefix,p_state,p_interest,p_parser,p_reducer);
END $$;
REVOKE ALL ON FUNCTION edda_commander.generation_finish_abort(),edda_commander.generation_abort_plan_inner(jsonb,boolean),edda_commander.generation_abort_plan(jsonb),edda_commander.generation_abort(jsonb) FROM PUBLIC;
DO $$ DECLARE owner_name TEXT;signature TEXT;BEGIN
 SELECT roles->>'owner' INTO STRICT owner_name FROM edda_commander.role_binding WHERE singleton;
 FOREACH signature IN ARRAY ARRAY['generation_finish_abort()','generation_abort_plan_inner(jsonb,boolean)','generation_abort_plan(jsonb)','generation_abort(jsonb)'] LOOP EXECUTE format('ALTER FUNCTION edda_commander.%s OWNER TO %I',signature,owner_name);END LOOP;
END $$;
