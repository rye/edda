-- Explicit operator generation lifecycle. Legacy limits remain4/4 until CAS
-- configuration. Checkpoint payload reclamation never removes raw or identity.
ALTER TABLE edda_commander.checkpoint ADD COLUMN payload_state TEXT NOT NULL DEFAULT 'resident' CHECK(payload_state IN('resident','pruned'));
ALTER TABLE edda_commander.checkpoint ALTER COLUMN state_bytes DROP NOT NULL;
ALTER TABLE edda_commander.checkpoint ADD COLUMN state_bytes_length INTEGER;
UPDATE edda_commander.checkpoint SET state_bytes_length=octet_length(state_bytes);
ALTER TABLE edda_commander.checkpoint ALTER COLUMN state_bytes_length SET NOT NULL;
ALTER TABLE edda_commander.checkpoint ADD CONSTRAINT checkpoint_declared_length CHECK(state_bytes_length BETWEEN 2 AND 1048576);
ALTER TABLE edda_commander.checkpoint ADD CONSTRAINT checkpoint_payload_shape CHECK((payload_state='resident' AND state_bytes IS NOT NULL AND octet_length(state_bytes) BETWEEN 2 AND 1048576) OR (payload_state='pruned' AND state_bytes IS NULL));
CREATE TABLE edda_commander.generation_policy (
 singleton BOOLEAN PRIMARY KEY CHECK(singleton),version INTEGER NOT NULL CHECK(version=1),
 revision BIGINT NOT NULL CHECK(revision>=0),configured BOOLEAN NOT NULL,
 resident_limit INTEGER NOT NULL CHECK(resident_limit BETWEEN 1 AND 4),metadata_limit INTEGER NOT NULL CHECK(metadata_limit BETWEEN 1 AND 128),
 updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
 CHECK((configured AND revision>0) OR (NOT configured AND revision=0 AND resident_limit=4 AND metadata_limit=4))
);
INSERT INTO edda_commander.generation_policy(singleton,version,revision,configured,resident_limit,metadata_limit) VALUES(true,1,0,false,4,4);
CREATE FUNCTION edda_commander.generation_policy() RETURNS JSONB
LANGUAGE sql STABLE SET search_path=pg_catalog,pg_temp AS $$
 SELECT p.body||jsonb_build_object('sha256',encode(sha256(convert_to(p.body::text,'UTF8')),'hex')) FROM
 (SELECT jsonb_build_object('version',version,'revision',revision,'configured',configured,'resident_limit',resident_limit,'metadata_limit',metadata_limit) AS body FROM edda_commander.generation_policy WHERE singleton) p
$$;
CREATE FUNCTION edda_commander.generation_usage() RETURNS JSONB
LANGUAGE sql STABLE SET search_path=pg_catalog,pg_temp AS $$
 SELECT jsonb_build_object('total_metadata',count(*),'resident_generations',count(*) FILTER(WHERE g.state IN('active','building') OR c.payload_state='resident'),'pruned_checkpoints',count(*) FILTER(WHERE c.payload_state='pruned'),'resident_payload_bytes',coalesce(sum(octet_length(c.state_bytes)) FILTER(WHERE c.payload_state='resident'),0))
 FROM edda_commander.generation g LEFT JOIN edda_commander.checkpoint c ON c.generation_id=g.id
$$;
CREATE FUNCTION edda_commander.generation_assert_operator() RETURNS VOID
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
BEGIN
 PERFORM edda_commander.rebind_assert_operator();
 IF EXISTS(SELECT 1 FROM edda_commander.physical_rebind WHERE state<>'verified') THEN RAISE EXCEPTION 'generation lifecycle refuses unfinished physical rebind';END IF;
END $$;
CREATE FUNCTION edda_commander.generation_require_capacity() RETURNS VOID
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
DECLARE p JSONB;u JSONB;
BEGIN
 PERFORM pg_advisory_xact_lock(734781943::int8);
 p:=edda_commander.generation_policy();u:=edda_commander.generation_usage();
 IF (u->>'total_metadata')::integer>=(p->>'metadata_limit')::integer OR (u->>'resident_generations')::integer>=(p->>'resident_limit')::integer THEN RAISE EXCEPTION 'generation resident/metadata capacity reached';END IF;
END $$;
CREATE FUNCTION edda_commander.generation_validate_insert() RETURNS TRIGGER
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
BEGIN
 PERFORM edda_commander.generation_require_capacity();
 IF NEW.state<>'building' THEN RAISE EXCEPTION 'new generation identity must begin as a reserved building generation';END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER generation_capacity BEFORE INSERT ON edda_commander.generation FOR EACH ROW EXECUTE FUNCTION edda_commander.generation_validate_insert();
CREATE FUNCTION edda_commander.generation_validate_transition() RETURNS TRIGGER
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
BEGIN
 PERFORM pg_advisory_xact_lock(734781943::int8);
 IF (NEW.id,NEW.parser_version,NEW.reducer_version,NEW.created_at) IS DISTINCT FROM (OLD.id,OLD.parser_version,OLD.reducer_version,OLD.created_at) OR (OLD.state='retired' AND NEW.state<>'retired') OR (OLD.state='active' AND NEW.state NOT IN('active','retired')) OR (OLD.state='building' AND NEW.state NOT IN('building','active')) THEN RAISE EXCEPTION 'generation identity/version or retired state is immutable';END IF;
 IF NEW.state='active' AND NOT EXISTS(SELECT 1 FROM edda_commander.checkpoint WHERE generation_id=NEW.id AND payload_state='resident' AND state_bytes IS NOT NULL) THEN RAISE EXCEPTION 'active generation requires a resident checkpoint';END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER generation_transition BEFORE UPDATE ON edda_commander.generation FOR EACH ROW EXECUTE FUNCTION edda_commander.generation_validate_transition();
CREATE FUNCTION edda_commander.generation_protect_identity() RETURNS TRIGGER
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
BEGIN RAISE EXCEPTION 'generation identities and checkpoint metadata cannot be deleted';END $$;
CREATE TRIGGER generation_identity_no_delete BEFORE DELETE ON edda_commander.generation FOR EACH ROW EXECUTE FUNCTION edda_commander.generation_protect_identity();
CREATE TRIGGER checkpoint_metadata_no_delete BEFORE DELETE ON edda_commander.checkpoint FOR EACH ROW EXECUTE FUNCTION edda_commander.generation_protect_identity();
CREATE FUNCTION edda_commander.checkpoint_payload_transition() RETURNS TRIGGER
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
DECLARE state TEXT;u JSONB;p JSONB;
BEGIN
 PERFORM pg_advisory_xact_lock(734781943::int8);
 IF TG_OP='UPDATE' AND NEW.generation_id IS DISTINCT FROM OLD.generation_id THEN RAISE EXCEPTION 'checkpoint identity cannot be moved';END IF;
 SELECT g.state INTO STRICT state FROM edda_commander.generation g WHERE g.id=NEW.generation_id;
 IF NEW.payload_state='pruned' THEN
  IF TG_OP<>'UPDATE' OR state<>'retired' OR OLD.payload_state NOT IN('resident','pruned') OR NEW.state_bytes IS NOT NULL OR EXISTS(SELECT 1 FROM edda_commander.progress WHERE active_generation=NEW.generation_id) OR EXISTS(SELECT 1 FROM edda_commander.physical_rebind WHERE intent->'previous'->>'generation_id'=NEW.generation_id::text OR intent->'next'->>'generation_id'=NEW.generation_id::text) THEN RAISE EXCEPTION 'checkpoint payload is protected or not a retired resident';END IF;
  IF (NEW.generation_id,NEW.processed_through,NEW.prefix_sha256,NEW.state_sha256,NEW.confirmed_position,NEW.observed_at,NEW.received_at_unix,NEW.updated_at,NEW.state_bytes_length) IS DISTINCT FROM (OLD.generation_id,OLD.processed_through,OLD.prefix_sha256,OLD.state_sha256,OLD.confirmed_position,OLD.observed_at,OLD.received_at_unix,OLD.updated_at,OLD.state_bytes_length) THEN RAISE EXCEPTION 'pruning cannot alter checkpoint metadata';END IF;
 ELSE
  IF NEW.state_bytes IS NULL OR (TG_OP='UPDATE' AND OLD.payload_state='pruned') THEN RAISE EXCEPTION 'resident payload required; pruned identities are not reusable builds';END IF;
  IF TG_OP='UPDATE' AND state='retired' AND NEW IS DISTINCT FROM OLD THEN RAISE EXCEPTION 'retired checkpoint state cannot be rewritten';END IF;
  NEW.state_bytes_length:=octet_length(NEW.state_bytes);
  IF TG_OP='INSERT' AND state='retired' THEN
   p:=edda_commander.generation_policy();u:=edda_commander.generation_usage();
   IF (u->>'resident_generations')::integer>=(p->>'resident_limit')::integer THEN RAISE EXCEPTION 'resident checkpoint capacity reached';END IF;
  END IF;
 END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER checkpoint_payload_guard BEFORE INSERT OR UPDATE ON edda_commander.checkpoint FOR EACH ROW EXECUTE FUNCTION edda_commander.checkpoint_payload_transition();
CREATE FUNCTION edda_commander.generation_fence() RETURNS JSONB
LANGUAGE plpgsql STABLE SET search_path=pg_catalog,pg_temp AS $$
DECLARE result JSONB;
BEGIN
 SELECT jsonb_build_object('authority',edda_commander.rebind_authority(),'policy',edda_commander.generation_policy(),'active_through',c.processed_through::text,'active_prefix_sha256',c.prefix_sha256,'active_state_sha256',c.state_sha256) INTO STRICT result FROM edda_commander.progress s JOIN edda_commander.generation g ON g.id=s.active_generation AND g.state='active' JOIN edda_commander.checkpoint c ON c.generation_id=g.id AND c.payload_state='resident' WHERE s.singleton AND s.bootstrap_complete AND s.receipt_through=s.received_through AND s.highest_sequence=s.receipt_through AND c.processed_through=s.receipt_through AND c.prefix_sha256=s.prefix_sha256 AND c.state_sha256=encode(sha256(c.state_bytes),'hex') AND NOT EXISTS(SELECT 1 FROM edda_commander.pending_receipt);
 RETURN result;
END $$;
CREATE FUNCTION edda_commander.generation_configure(p_request JSONB) RETURNS JSONB
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
DECLARE resident INTEGER;metadata INTEGER;u JSONB;
BEGIN
 PERFORM edda_commander.generation_assert_operator();
 IF p_request IS NULL OR jsonb_typeof(p_request) IS DISTINCT FROM 'object' OR octet_length(p_request::text)>16384 OR NOT(p_request ?& ARRAY['version','fence','resident_limit','metadata_limit']) OR (p_request-ARRAY['version','fence','resident_limit','metadata_limit'])<>'{}'::jsonb OR jsonb_typeof(p_request->'version') IS DISTINCT FROM 'number' OR p_request->>'version' IS DISTINCT FROM '1' OR jsonb_typeof(p_request->'resident_limit') IS DISTINCT FROM 'number' OR jsonb_typeof(p_request->'metadata_limit') IS DISTINCT FROM 'number' OR (p_request->'resident_limit')::text!~'^[1-4]$' OR (p_request->'metadata_limit')::text!~'^[0-9]{1,3}$' THEN RAISE EXCEPTION 'invalid finite generation policy request';END IF;
 IF p_request->'fence' IS DISTINCT FROM edda_commander.generation_fence() THEN RAISE EXCEPTION 'generation policy authority/checkpoint/revision CAS changed';END IF;
 resident:=(p_request->>'resident_limit')::integer;metadata:=(p_request->>'metadata_limit')::integer;u:=edda_commander.generation_usage();
 IF metadata NOT BETWEEN 1 AND 128 OR (u->>'total_metadata')::integer>metadata OR (u->>'resident_generations')::integer>resident THEN RAISE EXCEPTION 'generation policy is below retained metadata or resident usage';END IF;
 UPDATE edda_commander.generation_policy SET configured=true,revision=revision+1,resident_limit=resident,metadata_limit=metadata,updated_at=clock_timestamp() WHERE singleton;
 RETURN edda_commander.generation_policy();
END $$;
CREATE FUNCTION edda_commander.generation_plan_inner(p_ids JSONB,p_allow_pruned BOOLEAN) RETURNS JSONB
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
DECLARE v JSONB;n INTEGER;g edda_commander.generation%ROWTYPE;c edda_commander.checkpoint%ROWTYPE;items JSONB:='[]'::jsonb;body JSONB;expected_prefix TEXT;
BEGIN
 PERFORM edda_commander.generation_assert_operator();
 IF p_ids IS NULL OR jsonb_typeof(p_ids) IS DISTINCT FROM 'array' OR jsonb_array_length(p_ids) NOT BETWEEN 1 AND 3 OR octet_length(p_ids::text)>512 OR p_allow_pruned IS NULL THEN RAISE EXCEPTION 'bounded generation candidate IDs required';END IF;
 FOR v IN SELECT value FROM jsonb_array_elements(p_ids) LOOP IF jsonb_typeof(v) IS DISTINCT FROM 'string' OR v#>>'{}'!~'^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$' THEN RAISE EXCEPTION 'invalid generation candidate identity';END IF;END LOOP;
 SELECT count(DISTINCT value) INTO n FROM jsonb_array_elements(p_ids);IF n<>jsonb_array_length(p_ids) THEN RAISE EXCEPTION 'duplicate generation candidate';END IF;
 FOR g IN SELECT * FROM edda_commander.generation WHERE id IN(SELECT (value#>>'{}')::uuid FROM jsonb_array_elements(p_ids)) ORDER BY id FOR UPDATE LOOP
  SELECT * INTO STRICT c FROM edda_commander.checkpoint WHERE generation_id=g.id FOR UPDATE;
  IF g.state<>'retired' OR (c.payload_state<>'resident' AND NOT(p_allow_pruned AND c.payload_state='pruned')) OR EXISTS(SELECT 1 FROM edda_commander.progress WHERE active_generation=g.id) OR EXISTS(SELECT 1 FROM edda_commander.api_authority WHERE generation_id=g.id) OR EXISTS(SELECT 1 FROM edda_commander.physical_rebind WHERE intent->'previous'->>'generation_id'=g.id::text OR intent->'next'->>'generation_id'=g.id::text) THEN RAISE EXCEPTION 'generation checkpoint is active, building, referenced or already pruned';END IF;
  expected_prefix:=CASE WHEN c.processed_through=0 THEN repeat('0',64) ELSE (SELECT prefix_sha256 FROM edda_commander.raw_index WHERE source_sequence=c.processed_through) END;
  IF expected_prefix IS DISTINCT FROM c.prefix_sha256 OR c.processed_through>(SELECT received_through FROM edda_commander.progress WHERE singleton) OR (c.payload_state='resident' AND (c.state_sha256<>encode(sha256(c.state_bytes),'hex') OR c.state_bytes_length<>octet_length(c.state_bytes))) THEN RAISE EXCEPTION 'generation replay prefix/checkpoint proof differs';END IF;
  items:=items||jsonb_build_array(jsonb_build_object('generation_id',g.id,'parser_version',g.parser_version,'reducer_version',g.reducer_version,'processed_through',c.processed_through::text,'prefix_sha256',c.prefix_sha256,'state_sha256',c.state_sha256,'payload_bytes',c.state_bytes_length));
 END LOOP;
 IF jsonb_array_length(items)<>n THEN RAISE EXCEPTION 'generation candidate is missing';END IF;
 body:=jsonb_build_object('version',1,'fence',edda_commander.generation_fence(),'candidates',items);
 RETURN body||jsonb_build_object('sha256',encode(sha256(convert_to(body::text,'UTF8')),'hex'));
END $$;
CREATE FUNCTION edda_commander.generation_plan(p_ids JSONB) RETURNS JSONB
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$ BEGIN RETURN edda_commander.generation_plan_inner(p_ids,false);END $$;
CREATE FUNCTION edda_commander.generation_reclaim(p_plan JSONB) RETURNS JSONB
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
DECLARE ids JSONB;actual JSONB;n INTEGER;bytes BIGINT;
BEGIN
 PERFORM edda_commander.generation_assert_operator();
 IF p_plan IS NULL OR jsonb_typeof(p_plan) IS DISTINCT FROM 'object' OR octet_length(p_plan::text)>16384 OR NOT(p_plan ?& ARRAY['version','fence','candidates','sha256']) OR (p_plan-ARRAY['version','fence','candidates','sha256'])<>'{}'::jsonb OR jsonb_typeof(p_plan->'version') IS DISTINCT FROM 'number' OR p_plan->>'version' IS DISTINCT FROM '1' OR jsonb_typeof(p_plan->'candidates') IS DISTINCT FROM 'array' OR jsonb_array_length(p_plan->'candidates') NOT BETWEEN 1 AND 3 THEN RAISE EXCEPTION 'invalid bounded checkpoint reclamation plan';END IF;
 SELECT jsonb_agg(value->'generation_id') INTO ids FROM jsonb_array_elements(p_plan->'candidates');actual:=edda_commander.generation_plan_inner(ids,true);
 IF actual IS DISTINCT FROM p_plan THEN RAISE EXCEPTION 'checkpoint reclamation plan authority/policy/state CAS changed';END IF;
 SELECT count(*),coalesce(sum(state_bytes_length),0) INTO n,bytes FROM edda_commander.checkpoint WHERE generation_id IN(SELECT (value#>>'{}')::uuid FROM jsonb_array_elements(ids)) AND payload_state='resident';
 UPDATE edda_commander.checkpoint SET state_bytes=NULL,payload_state='pruned' WHERE generation_id IN(SELECT (value#>>'{}')::uuid FROM jsonb_array_elements(ids)) AND payload_state='resident';
 RETURN jsonb_build_object('status',CASE WHEN n=0 THEN 'coalesced' ELSE 'reclaimed' END,'newly_pruned',n,'logical_payload_bytes',bytes,'physical_reclamation_estimate',NULL,'generation_identities_deleted',false,'raw_records_deleted',false);
END $$;
-- Admission changes only derived residency; permanent metadata has its own cap.
CREATE OR REPLACE FUNCTION edda_commander.new_generation_unchecked(p_parser INTEGER,p_reducer INTEGER) RETURNS UUID
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
DECLARE token UUID;
BEGIN
 IF NOT edda_commander.operator() THEN RAISE EXCEPTION 'commander rebuild requires explicit offline operator';END IF;
 IF p_parser IS NULL OR p_reducer IS NULL OR p_parser NOT BETWEEN 1 AND 65535 OR p_reducer NOT BETWEEN 1 AND 65535 THEN RAISE EXCEPTION 'invalid parser/reducer version';END IF;
 PERFORM edda_commander.generation_require_capacity();token:=gen_random_uuid();INSERT INTO edda_commander.generation VALUES(token,p_parser,p_reducer,'building',clock_timestamp());RETURN token;
END $$;
-- Retain the old validator as a structural check; the new envelope adds an
-- optional policy fence and a finite128-identity history instead of4payloads.
ALTER FUNCTION edda_commander.valid_rebind_intent(JSONB) RENAME TO valid_rebind_intent_legacy28;
CREATE FUNCTION edda_commander.valid_rebind_intent(p JSONB) RETURNS BOOLEAN
LANGUAGE plpgsql IMMUTABLE SET search_path=pg_catalog,pg_temp AS $$
DECLARE n INTEGER;f JSONB;
BEGIN
 IF p IS NULL OR jsonb_typeof(p) IS DISTINCT FROM 'object' OR jsonb_typeof(p->'generation_count') IS DISTINCT FROM 'number' OR (p->'generation_count')::text!~'^[0-9]{1,3}$' THEN RETURN false;END IF;
 n:=(p->>'generation_count')::integer;IF n NOT BETWEEN 1 AND 127 THEN RETURN false;END IF;
 IF NOT(p ? 'policy_fence') AND n>3 THEN RETURN false;END IF;
 IF p ? 'policy_fence' THEN
  f:=p->'policy_fence';
  IF jsonb_typeof(f) IS DISTINCT FROM 'object' OR NOT(f ?& ARRAY['revision','sha256']) OR (f-ARRAY['revision','sha256'])<>'{}'::jsonb OR jsonb_typeof(f->'revision') IS DISTINCT FROM 'number' OR (f->'revision')::text!~'^[0-9]{1,19}$' OR (f->>'revision')::numeric>9223372036854775807 OR jsonb_typeof(f->'sha256') IS DISTINCT FROM 'string' OR f->>'sha256'!~'^[0-9a-f]{64}$' THEN RETURN false;END IF;
 END IF;
 RETURN edda_commander.valid_rebind_intent_legacy28((p-'policy_fence')||jsonb_build_object('generation_count',least(n,3)));
EXCEPTION WHEN invalid_text_representation OR numeric_value_out_of_range THEN RETURN false;
END $$;
ALTER TABLE edda_commander.physical_rebind DROP CONSTRAINT physical_rebind_intent_check;
ALTER TABLE edda_commander.physical_rebind ADD CONSTRAINT physical_rebind_intent_check CHECK(edda_commander.valid_rebind_intent(intent));
ALTER FUNCTION edda_commander.rebind_assert_proof(JSONB,BOOLEAN) RENAME TO rebind_assert_proof_legacy28;
CREATE FUNCTION edda_commander.rebind_assert_proof(p JSONB,p_applied BOOLEAN) RETURNS VOID
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
DECLARE policy JSONB;
BEGIN
 PERFORM edda_commander.rebind_assert_proof_legacy28(p,p_applied);policy:=edda_commander.generation_policy();
 IF p ? 'policy_fence' THEN
  IF p->'policy_fence' IS DISTINCT FROM jsonb_build_object('revision',policy->'revision','sha256',policy->'sha256') THEN RAISE EXCEPTION 'physical rebind generation policy CAS changed';END IF;
 ELSIF NOT EXISTS(SELECT 1 FROM edda_commander.physical_rebind WHERE state='verified' AND intent=p) THEN RAISE EXCEPTION 'physical rebind requires generation policy fence';END IF;
END $$;
CREATE OR REPLACE FUNCTION edda_commander.rebind_prepare(p JSONB) RETURNS JSONB
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
DECLARE old edda_commander.physical_rebind%ROWTYPE;policy JSONB;
BEGIN
 PERFORM edda_commander.rebind_assert_operator();
 IF NOT edda_commander.valid_rebind_intent(p) THEN RAISE EXCEPTION 'invalid bounded physical rebind intent';END IF;
 SELECT * INTO old FROM edda_commander.physical_rebind WHERE singleton FOR UPDATE;
 IF FOUND AND old.intent=p THEN PERFORM edda_commander.rebind_assert_proof(p,old.state<>'prepared');RETURN jsonb_build_object('state',old.state,'operation_id',p->'operation_id');END IF;
 IF FOUND AND old.state<>'verified' THEN RAISE EXCEPTION 'another physical rebind is pending';END IF;
 policy:=edda_commander.generation_policy();
 IF p->'policy_fence' IS DISTINCT FROM jsonb_build_object('revision',policy->'revision','sha256',policy->'sha256') THEN RAISE EXCEPTION 'physical rebind requires current generation policy fence';END IF;
 PERFORM edda_commander.rebind_assert_proof(p,false);PERFORM edda_commander.generation_require_capacity();
 IF EXISTS(SELECT 1 FROM edda_commander.generation WHERE id=(p->'next'->>'generation_id')::uuid) THEN RAISE EXCEPTION 'physical rebind generation identity conflict';END IF;
 INSERT INTO edda_commander.physical_rebind(singleton,intent,state) VALUES(true,p,'prepared') ON CONFLICT(singleton) DO UPDATE SET intent=EXCLUDED.intent,state='prepared',prepared_at=clock_timestamp(),applied_at=NULL,verified_at=NULL;
 RETURN jsonb_build_object('state','prepared','operation_id',p->'operation_id');
END $$;
REVOKE ALL ON FUNCTION edda_commander.generation_assert_operator(),edda_commander.generation_require_capacity(),edda_commander.generation_validate_insert(),edda_commander.generation_validate_transition(),edda_commander.generation_protect_identity(),edda_commander.checkpoint_payload_transition(),edda_commander.generation_fence(),edda_commander.generation_configure(jsonb),edda_commander.generation_plan_inner(jsonb,boolean),edda_commander.generation_plan(jsonb),edda_commander.generation_reclaim(jsonb),edda_commander.valid_rebind_intent(jsonb),edda_commander.rebind_assert_proof(jsonb,boolean) FROM PUBLIC;
DO $$ DECLARE owner_name TEXT;signature TEXT;BEGIN
 SELECT roles->>'owner' INTO STRICT owner_name FROM edda_commander.role_binding WHERE singleton;
 FOREACH signature IN ARRAY ARRAY['generation_assert_operator()','generation_require_capacity()','generation_validate_insert()','generation_validate_transition()','generation_protect_identity()','checkpoint_payload_transition()','generation_fence()','generation_configure(jsonb)','generation_plan_inner(jsonb,boolean)','generation_plan(jsonb)','generation_reclaim(jsonb)','valid_rebind_intent(jsonb)','rebind_assert_proof(jsonb,boolean)'] LOOP EXECUTE format('ALTER FUNCTION edda_commander.%s OWNER TO %I',signature,owner_name);END LOOP;
END $$;
REVOKE ALL ON edda_commander.generation_policy FROM PUBLIC;
REVOKE ALL ON FUNCTION edda_commander.generation_policy(),edda_commander.generation_usage() FROM PUBLIC;
DO $$ DECLARE owner_name TEXT;BEGIN
 SELECT roles->>'owner' INTO STRICT owner_name FROM edda_commander.role_binding WHERE singleton;
 EXECUTE format('ALTER TABLE edda_commander.generation_policy OWNER TO %I',owner_name);
 EXECUTE format('ALTER FUNCTION edda_commander.generation_policy() OWNER TO %I',owner_name);
 EXECUTE format('ALTER FUNCTION edda_commander.generation_usage() OWNER TO %I',owner_name);
END $$;
