-- Owner: edda-catalog. Private transient state is never part of public reads.
CREATE TABLE edda_retention.import_session (
 token UUID NOT NULL UNIQUE,transaction_id BIGINT PRIMARY KEY,operator_login TEXT NOT NULL,
 claim JSONB NOT NULL CHECK(pg_column_size(claim)<=32768),
 artifact_key TEXT NOT NULL REFERENCES edda_catalog.source_artifact(artifact_key),
 provider TEXT NOT NULL,families JSONB NOT NULL,tier TEXT NOT NULL,
 next_generation BIGINT NOT NULL,already_loaded BOOLEAN NOT NULL,
 source_seen NUMERIC(20,0)[] NOT NULL DEFAULT '{}',
 selected_seen NUMERIC(20,0)[] NOT NULL DEFAULT '{}',
 scanned_bytes BIGINT NOT NULL DEFAULT 0,systems BIGINT NOT NULL DEFAULT 0,bodies BIGINT NOT NULL DEFAULT 0,
 discarded_systems BIGINT NOT NULL DEFAULT 0,merged_systems BIGINT NOT NULL DEFAULT 0,
 rehydrated_systems BIGINT NOT NULL DEFAULT 0,audited_systems BIGINT NOT NULL DEFAULT 0,
 state TEXT NOT NULL DEFAULT 'open' CHECK(state IN ('open','finished')),receipt JSONB
);
CREATE TABLE edda_retention.import_tree_node (
 token UUID NOT NULL REFERENCES edda_retention.import_session(token) ON DELETE CASCADE,
 game_body_id BIGINT NOT NULL,parent_chain JSONB,pending INTEGER NOT NULL DEFAULT 0 CHECK(pending>=0),
 PRIMARY KEY(token,game_body_id)
);
CREATE INDEX import_tree_ready ON edda_retention.import_tree_node(token,pending);
CREATE TABLE edda_retention.import_tree_edge (
 token UUID NOT NULL REFERENCES edda_retention.import_session(token) ON DELETE CASCADE,
 child BIGINT NOT NULL,parent BIGINT NOT NULL,PRIMARY KEY(token,child,parent)
);
CREATE INDEX import_tree_parent ON edda_retention.import_tree_edge(token,parent);
CREATE TABLE edda_retention.import_chunk (
 token UUID NOT NULL REFERENCES edda_retention.import_session(token) ON DELETE CASCADE,
 record_ordinal INTEGER NOT NULL CHECK(record_ordinal BETWEEN 1 AND 64),
 chunk_ordinal INTEGER NOT NULL CHECK(chunk_ordinal BETWEEN 0 AND 31),
 raw BYTEA NOT NULL CHECK(octet_length(raw) BETWEEN 1 AND 1048576),
 PRIMARY KEY(token,record_ordinal,chunk_ordinal)
);
REVOKE ALL ON edda_retention.import_session,edda_retention.import_tree_node,edda_retention.import_tree_edge,edda_retention.import_chunk FROM PUBLIC;
-- A normalized JSON equality key prevents duplicate quarantine evidence from
-- equivalent numeric spellings/object order while preserving legacy digests.
CREATE INDEX unresolved_normalized_match ON edda_catalog.unresolved_public_entity(artifact_key,entity_kind,(coalesce(system_id,0)),(pg_catalog.jsonb_hash_extended(normalized_record,0)));

CREATE FUNCTION edda_retention.import_text(p JSONB,p_required BOOLEAN,p_max INTEGER) RETURNS TEXT
LANGUAGE plpgsql IMMUTABLE SET search_path=pg_catalog,pg_temp AS $$
DECLARE v TEXT;
BEGIN
 IF p IS NULL OR p='null'::jsonb THEN IF p_required THEN RAISE EXCEPTION 'required public text missing';END IF;RETURN NULL;END IF;
 IF jsonb_typeof(p)<>'string' THEN RAISE EXCEPTION 'invalid public text type';END IF;v:=p#>>'{}';
 IF (p_required AND v='') OR octet_length(v)>p_max OR v~'[[:cntrl:]]' THEN RAISE EXCEPTION 'invalid bounded public text';END IF;RETURN v;
END $$;
CREATE FUNCTION edda_retention.import_u64(p JSONB,p_text BOOLEAN,p_nullable BOOLEAN) RETURNS NUMERIC
LANGUAGE plpgsql IMMUTABLE SET search_path=pg_catalog,pg_temp AS $$
DECLARE v TEXT;n NUMERIC;
BEGIN
 IF p IS NULL OR p='null'::jsonb THEN IF p_nullable THEN RETURN NULL;END IF;RAISE EXCEPTION 'required public identity missing';END IF;
 IF jsonb_typeof(p)<>(CASE WHEN p_text THEN 'string' ELSE 'number' END) THEN RAISE EXCEPTION 'invalid public identity wire type';END IF;
 v:=p#>>'{}';IF v!~'^[0-9]{1,20}$' THEN RAISE EXCEPTION 'invalid unsigned public identity';END IF;n:=v::numeric;
 IF n>18446744073709551615 THEN RAISE EXCEPTION 'public identity outside unsigned range';END IF;RETURN n;
END $$;
CREATE FUNCTION edda_retention.import_number(p JSONB,p_max FLOAT8) RETURNS FLOAT8
LANGUAGE plpgsql IMMUTABLE SET search_path=pg_catalog,pg_temp AS $$
DECLARE v FLOAT8;
BEGIN
 IF p IS NULL OR p='null'::jsonb THEN RETURN NULL;END IF;
 IF jsonb_typeof(p)<>'number' THEN RAISE EXCEPTION 'invalid public unit wire type';END IF;v:=(p#>>'{}')::float8;
 IF v<0 OR v>p_max OR v NOT BETWEEN 0 AND '1.7976931348623157e308'::float8 THEN RAISE EXCEPTION 'invalid finite public unit';END IF;RETURN v;
END $$;
CREATE FUNCTION edda_retention.import_time(p JSONB,p_provider TEXT) RETURNS TIMESTAMPTZ
LANGUAGE plpgsql IMMUTABLE SET search_path=pg_catalog,pg_temp SET TimeZone='UTC' AS $$
DECLARE v TEXT;
BEGIN
 v:=edda_retention.import_text(p,false,64);IF v IS NULL THEN RETURN NULL;END IF;
 IF v!~'^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}([.][0-9]{1,9})?(Z|[+-][0-9]{2}:[0-9]{2})$'
 AND NOT(p_provider='edsm' AND v~'^[0-9]{4}-[0-9]{2}-[0-9]{2} [0-9]{2}:[0-9]{2}:[0-9]{2}$')
 THEN RAISE EXCEPTION 'invalid public source observation time';END IF;RETURN v::timestamptz;
END $$;

-- Whitelist/fill optional fields exactly like the normalized domain DTO.
CREATE FUNCTION edda_retention.import_body_shape(p JSONB,p_tier TEXT) RETURNS JSONB
LANGUAGE sql IMMUTABLE SET search_path=pg_catalog,pg_temp AS $$
 SELECT jsonb_build_object('game_body_id',p->'game_body_id','body_address',p->'body_address','name',p->'name',
 'body_type',p->'body_type','sub_type',p->'sub_type','landable',p->'landable','arrival_distance_ls',p->'arrival_distance_ls',
 'surface_temperature_k',p->'surface_temperature_k','parents',p->'parents',
 'material_percent',CASE WHEN p_tier='body_details' THEN 'null'::jsonb ELSE p->'material_percent' END,'observed_at',p->'observed_at')
 || CASE WHEN p->'provider_id' IS NOT NULL AND p->'provider_id'<>'null'::jsonb THEN jsonb_build_object('provider_id',p->'provider_id') ELSE '{}'::jsonb END
$$;
CREATE FUNCTION edda_retention.import_system_shape(p JSONB,p_tier TEXT) RETURNS JSONB
LANGUAGE sql IMMUTABLE SET search_path=pg_catalog,pg_temp AS $$
 SELECT jsonb_build_object('system_address',p->'system_address','name',p->'name','position_ly',p->'position_ly',
 'bodies',CASE WHEN p_tier='system_coordinates' OR p->'bodies' IS NULL OR p->'bodies'='null'::jsonb THEN 'null'::jsonb
 ELSE coalesce((SELECT jsonb_agg(edda_retention.import_body_shape(b,p_tier) ORDER BY n) FROM jsonb_array_elements(p->'bodies') WITH ORDINALITY x(b,n)),'[]'::jsonb) END,
 'observed_at',p->'observed_at','provider',p->'provider')
 || CASE WHEN p->'provider_id' IS NOT NULL AND p->'provider_id'<>'null'::jsonb THEN jsonb_build_object('provider_id',p->'provider_id') ELSE '{}'::jsonb END
$$;

-- Operates only on private nodes populated by the closed record port.
CREATE FUNCTION edda_retention.validate_import_tree(p_token UUID) RETURNS JSONB
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
DECLARE v_count BIGINT;v_bytes BIGINT;v_unresolved BIGINT;v_unknown BIGINT;v_front BIGINT[];v_step INTEGER:=0;
BEGIN
 SELECT count(*),coalesce(sum(octet_length(parent_chain::text)),0),count(*) FILTER(WHERE parent_chain IS NULL OR parent_chain='null'::jsonb)
 INTO v_count,v_bytes,v_unknown FROM edda_retention.import_tree_node WHERE token=p_token;
 IF v_count>100000 OR v_bytes>67108864 THEN RAISE EXCEPTION 'public parent evidence exceeds validation budget';END IF;
 IF EXISTS(SELECT 1 FROM edda_retention.import_tree_node WHERE token=p_token AND parent_chain IS NOT NULL AND parent_chain<>'null'::jsonb AND jsonb_typeof(parent_chain)<>'array') THEN RAISE EXCEPTION 'invalid public parent chain';END IF;
 IF EXISTS(SELECT 1 FROM edda_retention.import_tree_node n CROSS JOIN LATERAL jsonb_array_elements(nullif(n.parent_chain,'null'::jsonb)) e(v) WHERE n.token=p_token AND (jsonb_typeof(e.v)<>'object' OR (SELECT count(*) FROM jsonb_object_keys(e.v))<>1)) THEN RAISE EXCEPTION 'parent entry requires exactly one kind and ID';END IF;
 IF EXISTS(SELECT 1 FROM edda_retention.import_tree_node n CROSS JOIN LATERAL jsonb_array_elements(nullif(n.parent_chain,'null'::jsonb)) e(v) CROSS JOIN LATERAL jsonb_each(e.v) p(k,v) WHERE n.token=p_token AND (p.k='' OR octet_length(p.k)>256 OR p.k~'[[:cntrl:]]' OR edda_retention.import_u64(p.v,false,false)=n.game_body_id)) THEN RAISE EXCEPTION 'invalid or self-referential public parent';END IF;
 IF EXISTS(SELECT 1 FROM edda_retention.import_tree_node n CROSS JOIN LATERAL jsonb_array_elements(nullif(n.parent_chain,'null'::jsonb)) e(v) CROSS JOIN LATERAL jsonb_each(e.v) p(k,v) WHERE n.token=p_token GROUP BY n.game_body_id HAVING count(*)<>count(DISTINCT edda_retention.import_u64(p.v,false,false))) THEN RAISE EXCEPTION 'duplicate public ancestor';END IF;
 SELECT count(*) INTO v_unresolved FROM edda_retention.import_tree_node n CROSS JOIN LATERAL jsonb_array_elements(nullif(n.parent_chain,'null'::jsonb)) e(v) CROSS JOIN LATERAL jsonb_each(e.v) p(k,v)
 WHERE n.token=p_token AND NOT EXISTS(SELECT 1 FROM edda_retention.import_tree_node q WHERE q.token=p_token AND q.game_body_id::numeric=edda_retention.import_u64(p.v,false,false));
 INSERT INTO edda_retention.import_tree_edge SELECT p_token,n.game_body_id,q.game_body_id FROM edda_retention.import_tree_node n CROSS JOIN LATERAL jsonb_array_elements(nullif(n.parent_chain,'null'::jsonb)) e(v) CROSS JOIN LATERAL jsonb_each(e.v) p(k,v) JOIN edda_retention.import_tree_node q ON q.token=p_token AND q.game_body_id::numeric=edda_retention.import_u64(p.v,false,false) WHERE n.token=p_token;
 UPDATE edda_retention.import_tree_node n SET pending=e.n FROM (SELECT child,count(*)::integer AS n FROM edda_retention.import_tree_edge WHERE token=p_token GROUP BY child) e WHERE n.token=p_token AND n.game_body_id=e.child;
 LOOP
  SELECT array_agg(game_body_id) INTO v_front FROM edda_retention.import_tree_node WHERE token=p_token AND pending=0;
  EXIT WHEN v_front IS NULL;v_step:=v_step+1;IF v_step>100000 THEN RAISE EXCEPTION 'public tree validation exceeded work bound';END IF;
  UPDATE edda_retention.import_tree_node n SET pending=pending-e.n FROM (SELECT child,count(*)::integer AS n FROM edda_retention.import_tree_edge WHERE token=p_token AND parent=ANY(v_front) GROUP BY child) e WHERE n.token=p_token AND n.game_body_id=e.child;
  DELETE FROM edda_retention.import_tree_node WHERE token=p_token AND game_body_id=ANY(v_front);
  DELETE FROM edda_retention.import_tree_edge WHERE token=p_token AND parent=ANY(v_front);
 END LOOP;
 IF EXISTS(SELECT 1 FROM edda_retention.import_tree_node WHERE token=p_token) THEN RAISE EXCEPTION 'cycle in public body parent relationships';END IF;
 RETURN jsonb_build_object('unresolved_parents',v_unresolved,'unknown_parent_lists',v_unknown);
END $$;

CREATE FUNCTION edda_retention.project_import_system(p_system BIGINT,p_generation BIGINT) RETURNS VOID
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
DECLARE v_forced BOOLEAN;v_artifact TEXT;v_point JSONB;v_old JSONB;
BEGIN
 UPDATE edda_catalog.system_catalog s SET canonical_name=chosen.observed_name FROM (SELECT o.observed_name FROM edda_read.active_system_identity_observation o JOIN edda_catalog.source_artifact a USING(artifact_key) WHERE o.system_id=p_system ORDER BY o.observed_at DESC NULLS LAST,a.source_snapshot_key DESC,o.artifact_key DESC LIMIT 1) chosen WHERE s.id=p_system;
 UPDATE edda_catalog.body_catalog b SET canonical_name=chosen.observed_name FROM (SELECT DISTINCT ON(o.body_id) o.body_id,o.observed_name FROM edda_read.active_body_identity_observation o JOIN edda_catalog.body_catalog b ON b.id=o.body_id JOIN edda_catalog.source_artifact a USING(artifact_key) WHERE b.system_id=p_system ORDER BY o.body_id,o.observed_at DESC NULLS LAST,a.source_snapshot_key DESC,o.artifact_key DESC) chosen WHERE b.id=chosen.body_id;
 SELECT EXISTS(SELECT 1 FROM edda_catalog.position_selection s JOIN edda_read.active_system_identity_observation o ON o.system_id=s.system_id AND o.artifact_key=s.artifact_key WHERE s.system_id=p_system AND s.forced AND o.x_ly IS NOT NULL) INTO v_forced;
 IF v_forced THEN RETURN;END IF;
 SELECT o.artifact_key,jsonb_build_object('x',o.x_ly,'y',o.y_ly,'z',o.z_ly) INTO v_artifact,v_point FROM edda_read.active_system_identity_observation o JOIN edda_catalog.source_artifact a USING(artifact_key) WHERE o.system_id=p_system AND o.x_ly IS NOT NULL ORDER BY o.observed_at DESC NULLS LAST,a.source_snapshot_key DESC,o.artifact_key DESC LIMIT 1;
 SELECT jsonb_build_object('x',x_ly,'y',y_ly,'z',z_ly) INTO v_old FROM edda_catalog.system_positions WHERE system_id=p_system;
 IF v_artifact IS NOT NULL THEN
  IF v_old IS DISTINCT FROM v_point THEN
   INSERT INTO edda_catalog.position_correction_audit(system_id,selected_artifact_key,old_position,new_position,policy_version,reason,catalog_generation,actor) VALUES(p_system,v_artifact,v_old,v_point,'source-coordinate-v2','deterministic_public_source_selection',p_generation,session_user);
   INSERT INTO edda_catalog.system_positions VALUES(p_system,(v_point->>'x')::float8,(v_point->>'y')::float8,(v_point->>'z')::float8) ON CONFLICT(system_id) DO UPDATE SET x_ly=EXCLUDED.x_ly,y_ly=EXCLUDED.y_ly,z_ly=EXCLUDED.z_ly;
  END IF;
  INSERT INTO edda_catalog.position_selection(system_id,artifact_key,policy_version,forced) VALUES(p_system,v_artifact,'source-coordinate-v2',false) ON CONFLICT(system_id) DO UPDATE SET artifact_key=EXCLUDED.artifact_key,policy_version=EXCLUDED.policy_version,forced=false;
 ELSE
  SELECT o.artifact_key INTO v_artifact FROM edda_read.active_system_identity_observation o JOIN edda_catalog.source_artifact a USING(artifact_key) WHERE o.system_id=p_system ORDER BY o.observed_at DESC NULLS LAST,a.source_snapshot_key DESC,o.artifact_key DESC LIMIT 1;
  IF v_artifact IS NOT NULL THEN
   IF v_old IS NOT NULL THEN
    INSERT INTO edda_catalog.position_correction_audit(system_id,selected_artifact_key,old_position,new_position,policy_version,reason,catalog_generation,actor) VALUES(p_system,v_artifact,v_old,NULL,'source-coordinate-v2','active_parser_coordinates_unknown',p_generation,session_user);
    DELETE FROM edda_catalog.system_positions WHERE system_id=p_system;
   END IF;
   INSERT INTO edda_catalog.position_selection(system_id,artifact_key,policy_version,forced) VALUES(p_system,v_artifact,'source-coordinate-v2',false) ON CONFLICT(system_id) DO UPDATE SET artifact_key=EXCLUDED.artifact_key,policy_version=EXCLUDED.policy_version,forced=false;
  END IF;
 END IF;
END $$;

CREATE FUNCTION edda_catalog.begin_leased_import(p_job TEXT,p_fence BIGINT,p_worker TEXT,p_source TEXT,p_manifest TEXT) RETURNS UUID
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' SET TimeZone='UTC' AS $$
DECLARE v_claim JSONB;v_manifest JSONB;v_families JSONB;v_snapshot TEXT;v_key TEXT;v_prior TEXT;v_revision INTEGER;v_token UUID;
BEGIN
 IF p_manifest IS NULL OR octet_length(p_manifest)>1048576 THEN RAISE EXCEPTION 'invalid bounded public manifest';END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8);
 IF EXISTS(SELECT 1 FROM edda_retention.import_session WHERE transaction_id=txid_current()) THEN RAISE EXCEPTION 'one import session per transaction';END IF;
 v_claim:=edda_ingestion.catalog_import_claim(p_job,p_fence,p_worker,p_source);
 IF encode(sha256(convert_to(p_manifest,'UTF8')),'hex') IS DISTINCT FROM v_claim->>'manifest_sha256' THEN RAISE EXCEPTION 'registered source manifest changed';END IF;
 v_manifest:=p_manifest::jsonb;
 IF v_manifest->'format_version' NOT IN ('1'::jsonb,'2'::jsonb) OR v_manifest->'source_scan_complete' IS DISTINCT FROM 'true'::jsonb OR v_manifest->'coverage'->>'status' IS DISTINCT FROM 'partial'
 OR v_manifest->>'source' IS DISTINCT FROM v_claim->>'provider' OR v_manifest->>'source_sha256' IS DISTINCT FROM v_claim->>'upstream_sha256'
 OR v_manifest->>'output_sha256' IS DISTINCT FROM v_claim->>'output_sha256'
 OR (v_manifest->>'systems_selected')::bigint IS DISTINCT FROM jsonb_array_length(v_claim->'source_systems') OR (v_manifest->>'bodies_selected')::bigint IS DISTINCT FROM (v_claim->>'source_bodies')::bigint THEN RAISE EXCEPTION 'source manifest differs from verified registry';END IF;
 v_revision:=coalesce((v_manifest->>'normalizer_revision')::integer,(v_manifest->>'format_version')::integer);
 IF v_revision IS DISTINCT FROM (v_claim->>'normalizer_revision')::integer THEN RAISE EXCEPTION 'registered normalizer revision changed';END IF;
 v_families:=coalesce(v_manifest->'projection_families','["system","body"]'::jsonb);
 IF jsonb_typeof(v_families)<>'array' OR jsonb_array_length(v_families) NOT BETWEEN 1 AND 2 OR NOT(v_families<@'["system","body"]'::jsonb) THEN RAISE EXCEPTION 'invalid public projection families';END IF;
 SELECT jsonb_agg(v ORDER BY v) INTO v_families FROM (SELECT DISTINCT v FROM jsonb_array_elements(v_families) v) f;
 IF v_manifest ? 'public_system_sha256' AND (jsonb_typeof(v_manifest->'public_system_sha256')<>'string' OR v_manifest->>'public_system_sha256'!~'^[a-fA-F0-9]{64}$') THEN RAISE EXCEPTION 'invalid companion public coordinate digest';END IF;
 v_snapshot:=lower(v_claim->>'upstream_sha256')||':'||lower(coalesce(v_manifest->>'public_system_sha256',''));
 SELECT artifact_key INTO v_prior FROM edda_catalog.source_artifact WHERE provider=v_claim->>'provider' AND source_sha256=v_claim->>'upstream_sha256' AND output_sha256=v_claim->>'output_sha256' AND normalizer_revision=v_revision AND source_snapshot_key=v_snapshot AND (SELECT jsonb_agg(v ORDER BY v) FROM (SELECT DISTINCT v FROM jsonb_array_elements(coalesce(manifest->'projection_families','["system","body"]'::jsonb)) v) family_set)=v_families ORDER BY artifact_key LIMIT 1;
 v_key:=coalesce(v_prior,encode(sha256(convert_to((v_claim->>'provider')||':'||v_snapshot||':'||(v_claim->>'output_sha256')||':'||v_revision::text||':'||replace(v_families::text,', ',','),'UTF8')),'hex'));
 IF v_prior IS NULL THEN
  INSERT INTO edda_catalog.source_artifact(artifact_key,provider,source_sha256,output_sha256,manifest,coverage_status,normalizer_revision,source_snapshot_key) VALUES(v_key,v_claim->>'provider',v_claim->>'upstream_sha256',v_claim->>'output_sha256',edda_catalog.public_source_manifest(v_manifest),'partial',v_revision,v_snapshot);
 END IF;
 v_token:=gen_random_uuid();
 INSERT INTO edda_retention.import_session(token,transaction_id,operator_login,claim,artifact_key,provider,families,tier,next_generation,already_loaded)
 SELECT v_token,txid_current(),session_user,v_claim,v_key,v_claim->>'provider',v_families,v_claim->>'tier',generation+1,v_prior IS NOT NULL FROM edda_catalog.catalog_state WHERE singleton;
 RETURN v_token;
END $$;

-- Validate even unresolved/quarantined bodies before storing normalized source
-- evidence. A missing game identity is not permission to accept arbitrary JSON.
CREATE FUNCTION edda_retention.check_import_body(p JSONB,p_provider TEXT) RETURNS VOID
LANGUAGE plpgsql IMMUTABLE SET search_path=pg_catalog,pg_temp AS $$
DECLARE v RECORD;
BEGIN
 IF jsonb_typeof(p) IS DISTINCT FROM 'object' THEN RAISE EXCEPTION 'invalid public body record';END IF;
 PERFORM edda_retention.import_u64(p->'game_body_id',false,true);PERFORM edda_retention.import_u64(p->'body_address',true,true);
 PERFORM edda_retention.import_text(p->'name',true,512);PERFORM edda_retention.import_text(p->'body_type',false,512);PERFORM edda_retention.import_text(p->'sub_type',false,512);
 IF p->'provider_id' IS NOT NULL AND p->'provider_id'<>'null'::jsonb THEN PERFORM edda_retention.import_text(p->'provider_id',true,256);END IF;
 PERFORM edda_retention.import_number(p->'arrival_distance_ls','1.7976931348623157e308'::float8);PERFORM edda_retention.import_number(p->'surface_temperature_k','1.7976931348623157e308'::float8);PERFORM edda_retention.import_time(p->'observed_at',p_provider);
 IF p->'landable' IS NOT NULL AND p->'landable'<>'null'::jsonb AND jsonb_typeof(p->'landable')<>'boolean' THEN RAISE EXCEPTION 'invalid public landability';END IF;
 IF p->'parents' IS NOT NULL AND p->'parents'<>'null'::jsonb THEN
  IF jsonb_typeof(p->'parents')<>'array' THEN RAISE EXCEPTION 'invalid public parent chain';END IF;
  IF EXISTS(SELECT 1 FROM jsonb_array_elements(p->'parents') e WHERE jsonb_typeof(e)<>'object' OR (SELECT count(*) FROM jsonb_object_keys(e))<>1) THEN RAISE EXCEPTION 'parent entry requires one kind and ID';END IF;
  FOR v IN SELECT x.key,x.value FROM jsonb_array_elements(p->'parents') e(parent_entry) CROSS JOIN LATERAL jsonb_each(e.parent_entry) x(key,value) LOOP
   IF v.key='' OR octet_length(v.key)>256 OR v.key~'[[:cntrl:]]' THEN RAISE EXCEPTION 'invalid bounded parent kind';END IF;PERFORM edda_retention.import_u64(v.value,false,false);
  END LOOP;
  IF (SELECT count(*) FROM jsonb_array_elements(p->'parents'))<>(SELECT count(DISTINCT edda_retention.import_u64(x.v,false,false)) FROM jsonb_array_elements(p->'parents') e CROSS JOIN LATERAL jsonb_each(e) x(k,v)) THEN RAISE EXCEPTION 'duplicate public ancestor';END IF;
 END IF;
 IF p->'material_percent' IS NOT NULL AND p->'material_percent'<>'null'::jsonb THEN
  IF jsonb_typeof(p->'material_percent')<>'object' THEN RAISE EXCEPTION 'invalid public composition map';END IF;
  FOR v IN SELECT key,value FROM jsonb_each(p->'material_percent') LOOP
   IF v.key!~'^[A-Za-z0-9_]{1,64}$' OR v.value='null'::jsonb THEN RAISE EXCEPTION 'invalid public material value';END IF;PERFORM edda_retention.import_number(v.value,100);
  END LOOP;
 END IF;
END $$;

CREATE FUNCTION edda_catalog.apply_leased_record(p_token UUID,p_raw TEXT,p_normalized TEXT) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' SET TimeZone='UTC' AS $$
DECLARE c edda_retention.import_session%ROWTYPE;v_claim JSONB;v_raw JSONB;s JSONB;v_json JSON;
 v_address NUMERIC;v_all NUMERIC[];v_scope NUMERIC[];v_body_count BIGINT;v_system BIGINT;v_name TEXT;v_provider_id TEXT;
 v_time TIMESTAMPTZ;v_x FLOAT8;v_y FLOAT8;v_z FLOAT8;v_position JSONB;v_bound BIGINT;v_alias TEXT;v_tiers BIGINT;v_evicted BOOLEAN;v_legacy BOOLEAN;
 bj JSON;b JSONB;v_record TEXT;v_digest TEXT;v_game NUMERIC;v_body BIGINT;v_body_address NUMERIC;v_body_provider TEXT;v_body_name TEXT;v_arrival FLOAT8;v_temperature FLOAT8;v_body_time TIMESTAMPTZ;v_material RECORD;v_percent FLOAT8;
 v_missing BIGINT:=0;v_tree JSONB;v_details TEXT[]:='{}';v_materials TEXT[]:='{}';v_attrs_unknown BOOLEAN:=false;v_materials_unknown BOOLEAN:=false;v_keys_unknown BOOLEAN:=false;
 v_tier TEXT;v_status TEXT;v_fields JSONB;v_reasons JSONB;v_family TEXT;
BEGIN
 IF p_token IS NULL OR p_raw IS NULL OR p_normalized IS NULL OR octet_length(p_raw)>33554432 OR octet_length(p_normalized)>33554432 OR right(p_raw,1)<>chr(10) THEN RAISE EXCEPTION 'invalid bounded prepared record';END IF;
 SELECT * INTO STRICT c FROM edda_retention.import_session WHERE token=p_token AND transaction_id=txid_current() AND operator_login=session_user FOR UPDATE;
 IF c.state<>'open' THEN RAISE EXCEPTION 'import is already finalized';END IF;
 v_claim:=edda_ingestion.catalog_import_claim(c.claim->>'job_id',(c.claim->>'fence')::bigint,c.claim->>'worker_id',c.claim->>'source_id');
 IF v_claim IS DISTINCT FROM c.claim THEN RAISE EXCEPTION 'frozen import lease changed';END IF;
 v_raw:=p_raw::jsonb;v_json:=p_normalized::json;s:=p_normalized::jsonb;
 IF jsonb_typeof(v_raw)<>'object' OR jsonb_typeof(v_raw->'system')<>'object' OR jsonb_typeof(s)<>'object'
 OR s IS DISTINCT FROM edda_retention.import_system_shape(v_raw->'system',c.tier) OR s->>'provider' IS DISTINCT FROM c.provider
 THEN RAISE EXCEPTION 'normalized public record differs from prepared bytes';END IF;
 v_address:=edda_retention.import_u64(s->'system_address',true,false);
 SELECT array_agg(x::numeric) INTO v_all FROM jsonb_array_elements_text(c.claim->'source_systems') x;
 SELECT array_agg(x::numeric) INTO v_scope FROM jsonb_array_elements_text(c.claim->'systems') x;
 IF v_address=ANY(c.source_seen) OR NOT(v_address=ANY(v_all)) THEN RAISE EXCEPTION 'duplicate or out-of-source public system';END IF;
 v_body_count:=CASE WHEN v_raw->'system'->'bodies' IS NULL OR v_raw->'system'->'bodies'='null'::jsonb THEN 0 ELSE jsonb_array_length(v_raw->'system'->'bodies') END;
 IF v_body_count>0 THEN PERFORM edda_retention.check_import_body(raw_body.value,c.provider) FROM jsonb_array_elements(v_raw->'system'->'bodies') raw_body(value);END IF;
 IF c.scanned_bytes+octet_length(p_raw)>(c.claim->>'max_bytes')::bigint OR c.scanned_bytes+octet_length(p_raw)>(c.claim->>'source_bytes')::bigint
 OR c.systems+1>64 OR c.systems+1>cardinality(v_all) OR c.bodies+v_body_count>(c.claim->>'max_bodies')::bigint OR c.bodies+v_body_count>(c.claim->>'source_bodies')::bigint
 THEN RAISE EXCEPTION 'prepared record exceeds frozen import budgets';END IF;
 -- Finite disk-backed checksum staging: one-MiB chunks, at most 64MiB per
 -- session. Only the definer can write them; callers cannot substitute hashes.
 INSERT INTO edda_retention.import_chunk(token,record_ordinal,chunk_ordinal,raw)
 SELECT p_token,(c.systems+1)::integer,n,substring(convert_to(p_raw,'UTF8') FROM n*1048576+1 FOR 1048576)
 FROM generate_series(0,(octet_length(p_raw)-1)/1048576) n;
 UPDATE edda_retention.import_session SET scanned_bytes=scanned_bytes+octet_length(p_raw),systems=systems+1,bodies=bodies+v_body_count,source_seen=array_append(source_seen,v_address) WHERE token=p_token;
 IF NOT(v_address=ANY(v_scope)) THEN
  UPDATE edda_retention.import_session SET discarded_systems=discarded_systems+1 WHERE token=p_token;RETURN;
 END IF;
 UPDATE edda_retention.import_session SET selected_seen=array_append(selected_seen,v_address) WHERE token=p_token;
 -- Registry scope is an admission index, not authority for the observation
 -- clock. Recheck actual selected stream times, even on already retained data.
 IF c.claim->>'required_observed_after' IS NOT NULL THEN
  IF c.tier='system_coordinates' THEN
   IF s->'position_ly'='null'::jsonb OR edda_retention.import_time(s->'observed_at',c.provider) IS NULL OR edda_retention.import_time(s->'observed_at',c.provider)<(c.claim->>'required_observed_after')::timestamptz THEN RAISE EXCEPTION 'actual coordinate observation does not satisfy required freshness';END IF;
  ELSIF v_body_count=0 OR EXISTS(SELECT 1 FROM jsonb_array_elements(v_raw->'system'->'bodies') raw_body(value) WHERE edda_retention.import_time(raw_body.value->'observed_at',c.provider) IS NULL OR edda_retention.import_time(raw_body.value->'observed_at',c.provider)<(c.claim->>'required_observed_after')::timestamptz) THEN RAISE EXCEPTION 'actual body observations do not satisfy required freshness';
  END IF;
 END IF;
 IF c.already_loaded THEN
  SELECT count(*),coalesce(bool_or(q.status='evicted'),false),coalesce(bool_or(q.selection_policy='legacy-exact-source-system-v1'),false) INTO v_tiers,v_evicted,v_legacy FROM edda_catalog.source_system_coverage q JOIN edda_catalog.system_catalog k ON k.id=q.system_id WHERE q.artifact_key=c.artifact_key AND k.system_address=v_address AND q.tier=c.tier;
  IF v_tiers>0 AND NOT v_evicted AND NOT v_legacy THEN RETURN;END IF;
  UPDATE edda_retention.import_session SET rehydrated_systems=rehydrated_systems+CASE WHEN v_evicted THEN 1 ELSE 0 END,audited_systems=audited_systems+CASE WHEN v_evicted THEN 0 ELSE 1 END WHERE token=p_token;
 END IF;
 v_name:=edda_retention.import_text(s->'name',true,512);v_provider_id:=CASE WHEN s ? 'provider_id' THEN edda_retention.import_text(s->'provider_id',true,256) ELSE NULL END;
 v_time:=edda_retention.import_time(s->'observed_at',c.provider);v_position:=s->'position_ly';
 IF v_position<>'null'::jsonb THEN
  IF jsonb_typeof(v_position)<>'object' OR NOT(v_position ?& ARRAY['x','y','z']) OR EXISTS(SELECT 1 FROM jsonb_object_keys(v_position) k WHERE k<>ALL(ARRAY['x','y','z'])) OR EXISTS(SELECT 1 FROM jsonb_each(v_position) e WHERE jsonb_typeof(e.value)<>'number') THEN RAISE EXCEPTION 'invalid public coordinates';END IF;
  v_x:=(v_position->>'x')::float8;v_y:=(v_position->>'y')::float8;v_z:=(v_position->>'z')::float8;
  IF NOT(v_x BETWEEN '-1.7976931348623157e308'::float8 AND '1.7976931348623157e308'::float8 AND v_y BETWEEN '-1.7976931348623157e308'::float8 AND '1.7976931348623157e308'::float8 AND v_z BETWEEN '-1.7976931348623157e308'::float8 AND '1.7976931348623157e308'::float8) THEN RAISE EXCEPTION 'nonfinite public coordinates';END IF;
 END IF;
 INSERT INTO edda_catalog.system_catalog(system_address,canonical_name) VALUES(v_address,v_name) ON CONFLICT(system_address) DO UPDATE SET system_address=EXCLUDED.system_address RETURNING id INTO v_system;
 INSERT INTO edda_catalog.system_name_alias VALUES(v_system,lower(v_name),v_name,c.artifact_key) ON CONFLICT DO NOTHING;
 FOREACH v_alias IN ARRAY (CASE WHEN v_provider_id IS NULL THEN ARRAY['id64:'||v_address::text] ELSE ARRAY['id64:'||v_address::text,'id:'||v_provider_id] END) LOOP
  INSERT INTO edda_catalog.system_provider_alias VALUES(c.provider,v_alias,v_system,c.artifact_key) ON CONFLICT(provider,external_key) DO UPDATE SET system_id=EXCLUDED.system_id WHERE edda_catalog.system_provider_alias.system_id=EXCLUDED.system_id RETURNING system_id INTO v_bound;
  IF v_bound IS DISTINCT FROM v_system THEN RAISE EXCEPTION 'provider system identity conflict';END IF;
 END LOOP;
 INSERT INTO edda_catalog.system_identity_observation(artifact_key,system_id,observed_name,provider_id,observed_at,x_ly,y_ly,z_ly) VALUES(c.artifact_key,v_system,v_name,v_provider_id,v_time,v_x,v_y,v_z)
 ON CONFLICT(artifact_key,system_id) DO UPDATE SET observed_name=EXCLUDED.observed_name,provider_id=EXCLUDED.provider_id,observed_at=EXCLUDED.observed_at,x_ly=EXCLUDED.x_ly,y_ly=EXCLUDED.y_ly,z_ly=EXCLUDED.z_ly,evidence_basis='normalized_public_source' WHERE edda_catalog.system_identity_observation.evidence_basis='legacy_public_projection';
 INSERT INTO edda_catalog.system_source VALUES(c.artifact_key,v_system) ON CONFLICT DO NOTHING;
 IF s->'bodies'<>'null'::jsonb THEN
  IF jsonb_typeof(s->'bodies')<>'array' THEN RAISE EXCEPTION 'invalid normalized public body list';END IF;
  FOR bj IN SELECT value FROM json_array_elements(v_json->'bodies') LOOP
   b:=bj::jsonb;v_record:=bj::text;
   IF jsonb_typeof(b)<>'object' THEN RAISE EXCEPTION 'invalid normalized public body';END IF;
   v_game:=edda_retention.import_u64(b->'game_body_id',false,true);v_body_address:=edda_retention.import_u64(b->'body_address',true,true);
   v_body_provider:=CASE WHEN b ? 'provider_id' THEN edda_retention.import_text(b->'provider_id',true,256) ELSE NULL END;
   v_body_name:=edda_retention.import_text(b->'name',true,512);
   IF v_game IS NULL AND v_body_address IS NOT NULL THEN SELECT game_body_id::numeric INTO v_game FROM edda_catalog.body_catalog WHERE system_id=v_system AND body_address=v_body_address;END IF;
   IF v_game IS NULL THEN
    v_alias:=CASE WHEN v_body_provider IS NOT NULL THEN 'id:'||v_body_provider WHEN v_body_address IS NOT NULL THEN 'id64:'||v_body_address::text ELSE NULL END;
    IF v_alias IS NOT NULL THEN SELECT k.game_body_id::numeric INTO v_game FROM edda_catalog.body_provider_alias a JOIN edda_catalog.body_catalog k ON k.id=a.body_id WHERE a.provider=c.provider AND a.system_id=v_system AND a.external_key=v_alias;END IF;
   END IF;
   v_digest:=encode(sha256(convert_to('{"entity_kind":"body","record":'||v_record||',"system_scope":'||v_system::text||'}','UTF8')),'hex');
   IF v_game IS NULL THEN
    INSERT INTO edda_catalog.unresolved_public_entity(artifact_key,record_digest,entity_kind,system_id,provider_id,normalized_record,reason)
    SELECT c.artifact_key,v_digest,'body',v_system,v_body_provider,b,'unresolved_provider_body_identity'
    WHERE NOT EXISTS(SELECT 1 FROM edda_catalog.unresolved_public_entity WHERE artifact_key=c.artifact_key AND entity_kind='body' AND coalesce(system_id,0)=v_system AND pg_catalog.jsonb_hash_extended(normalized_record,0)=pg_catalog.jsonb_hash_extended(b,0) AND normalized_record=b)
    ON CONFLICT DO NOTHING;
    v_missing:=v_missing+1;CONTINUE;
   END IF;
   IF v_game>9223372036854775807 THEN RAISE EXCEPTION 'game body ID outside catalog range';END IF;
   INSERT INTO edda_retention.import_tree_node(token,game_body_id,parent_chain) VALUES(p_token,v_game::bigint,nullif(b->'parents','null'::jsonb));
   v_arrival:=edda_retention.import_number(b->'arrival_distance_ls','1.7976931348623157e308'::float8);v_temperature:=edda_retention.import_number(b->'surface_temperature_k','1.7976931348623157e308'::float8);
   v_body_time:=edda_retention.import_time(b->'observed_at',c.provider);
   IF b->'landable'<>'null'::jsonb AND jsonb_typeof(b->'landable')<>'boolean' THEN RAISE EXCEPTION 'invalid public landability';END IF;
   PERFORM edda_retention.import_text(b->'body_type',false,512);PERFORM edda_retention.import_text(b->'sub_type',false,512);
   v_attrs_unknown:=v_attrs_unknown OR b->'body_type'='null'::jsonb OR b->'sub_type'='null'::jsonb OR b->'landable'='null'::jsonb OR v_arrival IS NULL OR v_temperature IS NULL;
   v_materials_unknown:=v_materials_unknown OR b->'material_percent'='null'::jsonb;
   INSERT INTO edda_catalog.body_catalog AS k(system_id,game_body_id,body_address,canonical_name) VALUES(v_system,v_game::bigint,v_body_address,v_body_name) ON CONFLICT(system_id,game_body_id) DO UPDATE SET body_address=coalesce(k.body_address,EXCLUDED.body_address) WHERE k.body_address IS NULL OR EXCLUDED.body_address IS NULL OR k.body_address=EXCLUDED.body_address RETURNING id INTO v_body;
   IF v_body IS NULL THEN RAISE EXCEPTION 'body address conflict requires explicit reconciliation';END IF;
   INSERT INTO edda_catalog.body_name_alias VALUES(v_body,v_body_name,c.artifact_key) ON CONFLICT DO NOTHING;
   FOREACH v_alias IN ARRAY (CASE WHEN v_body_provider IS NULL THEN CASE WHEN v_body_address IS NULL THEN '{}'::text[] ELSE ARRAY['id64:'||v_body_address::text] END ELSE CASE WHEN v_body_address IS NULL THEN ARRAY['id:'||v_body_provider] ELSE ARRAY['id:'||v_body_provider,'id64:'||v_body_address::text] END END) LOOP
    INSERT INTO edda_catalog.body_provider_alias VALUES(c.provider,v_system,v_alias,v_body,c.artifact_key) ON CONFLICT(provider,system_id,external_key) DO UPDATE SET body_id=EXCLUDED.body_id WHERE edda_catalog.body_provider_alias.body_id=EXCLUDED.body_id RETURNING body_id INTO v_bound;
    IF v_bound IS DISTINCT FROM v_body THEN RAISE EXCEPTION 'provider body identity conflict';END IF;
   END LOOP;
   INSERT INTO edda_catalog.body_identity_observation VALUES(c.artifact_key,v_body,v_body_name,v_body_provider,v_body_time) ON CONFLICT DO NOTHING;
   UPDATE edda_catalog.unresolved_public_entity SET resolved_system_id=v_system,resolved_body_id=v_body WHERE artifact_key=c.artifact_key AND entity_kind='body' AND coalesce(system_id,0)=v_system AND pg_catalog.jsonb_hash_extended(normalized_record,0)=pg_catalog.jsonb_hash_extended(b,0) AND normalized_record=b;
   INSERT INTO edda_catalog.body_observation(artifact_key,body_id,observed_name,landable,arrival_distance_ls,temperature_k,observed_at,source_parent_chain,materials_supplied,body_type,sub_type,materials_retained)
   VALUES(c.artifact_key,v_body,v_body_name,(b->>'landable')::boolean,v_arrival,v_temperature,v_body_time,nullif(b->'parents','null'::jsonb),b->'material_percent'<>'null'::jsonb,b->>'body_type',b->>'sub_type',c.tier='body_materials')
   ON CONFLICT(artifact_key,body_id) DO UPDATE SET materials_retained=edda_catalog.body_observation.materials_retained OR EXCLUDED.materials_retained,materials_supplied=CASE WHEN EXCLUDED.materials_retained THEN EXCLUDED.materials_supplied ELSE edda_catalog.body_observation.materials_supplied END,body_type=coalesce(edda_catalog.body_observation.body_type,EXCLUDED.body_type),sub_type=coalesce(edda_catalog.body_observation.sub_type,EXCLUDED.sub_type)
   WHERE NOT edda_catalog.body_observation.materials_retained OR edda_catalog.body_observation.body_type IS NULL OR edda_catalog.body_observation.sub_type IS NULL;
   IF b->'material_percent'<>'null'::jsonb THEN
    IF jsonb_typeof(b->'material_percent')<>'object' THEN RAISE EXCEPTION 'invalid public material map';END IF;
    FOR v_material IN SELECT key,value FROM jsonb_each(b->'material_percent') LOOP
     IF v_material.key!~'^[A-Za-z0-9_]{1,64}$' THEN RAISE EXCEPTION 'invalid material key';END IF;
     v_percent:=edda_retention.import_number(v_material.value,100);
     IF v_percent IS NULL THEN RAISE EXCEPTION 'material percent cannot be null';END IF;
     IF EXISTS(SELECT 1 FROM edda_catalog.material_definition WHERE material_key=lower(v_material.key) AND category='raw') THEN
      INSERT INTO edda_catalog.body_material_observation VALUES(c.artifact_key,v_body,v_material.key,v_percent) ON CONFLICT DO NOTHING;
     ELSE
      INSERT INTO edda_catalog.unresolved_material_observation(artifact_key,body_id,provider_material_key,percent) VALUES(c.artifact_key,v_body,v_material.key,v_percent) ON CONFLICT DO NOTHING;v_keys_unknown:=true;
     END IF;
    END LOOP;
   END IF;
  END LOOP;
  v_tree:=edda_retention.validate_import_tree(p_token);
  IF (v_tree->>'unresolved_parents')::bigint>0 THEN v_details:=array_append(v_details,'unresolved_parent_identity');END IF;
  IF (v_tree->>'unknown_parent_lists')::bigint>0 THEN v_details:=array_append(v_details,'source_parent_chain_unknown');END IF;
  IF v_attrs_unknown THEN v_details:=array_append(v_details,'source_attributes_unknown');END IF;
  IF v_materials_unknown THEN v_materials:=array_append(v_materials,'source_material_fields_unknown');END IF;
  IF v_keys_unknown THEN v_materials:=array_append(v_materials,'unresolved_material_keys');END IF;
 END IF;
 INSERT INTO edda_catalog.body_parent_observation(artifact_key,system_id,child_body_id,depth,parent_kind,parent_game_body_id,parent_body_id)
 SELECT o.artifact_key,k.system_id,k.id,p.ordinality::integer-1,e.key,e.value::numeric,parent.id FROM edda_catalog.body_observation o JOIN edda_catalog.body_catalog k ON k.id=o.body_id CROSS JOIN LATERAL jsonb_array_elements(o.source_parent_chain) WITH ORDINALITY p(value,ordinality) CROSS JOIN LATERAL jsonb_each_text(p.value) e(key,value) LEFT JOIN edda_catalog.body_catalog parent ON parent.system_id=k.system_id AND parent.game_body_id::numeric=e.value::numeric WHERE o.artifact_key=c.artifact_key AND k.system_id=v_system ON CONFLICT DO NOTHING;
 FOREACH v_tier IN ARRAY ARRAY['system_coordinates','body_details','body_materials'] LOOP
  IF (c.tier='system_coordinates' AND v_tier<>'system_coordinates') OR (c.tier='body_details' AND v_tier='body_materials') THEN CONTINUE;END IF;
  v_family:=CASE WHEN v_tier='system_coordinates' THEN 'system' ELSE 'body' END;
  IF NOT(c.families ? v_family) THEN CONTINUE;END IF;
  IF v_tier='system_coordinates' THEN
   v_status:=CASE WHEN v_x IS NULL THEN 'unhydrated' ELSE 'complete' END;v_fields:='["public_identity","coordinates"]'::jsonb;
   v_reasons:=CASE WHEN v_x IS NULL THEN '["source_coordinates_unknown"]'::jsonb ELSE '[]'::jsonb END;
  ELSIF s->'bodies'='null'::jsonb THEN
   v_status:='unhydrated';v_fields:='[]'::jsonb;v_reasons:='["source_body_list_unknown"]'::jsonb;
  ELSE
   v_reasons:=to_jsonb(CASE WHEN v_tier='body_details' THEN v_details ELSE v_materials END);
   IF v_missing>0 THEN v_reasons:=v_reasons||'["unresolved_body_identity"]'::jsonb;END IF;
   v_status:=CASE WHEN jsonb_array_length(v_reasons)=0 THEN 'complete' ELSE 'partial' END;
   v_fields:=CASE WHEN v_tier='body_details' THEN '["body_identity","name","body_type","sub_type","landability","arrival_distance_ls","temperature_k","parent_chain"]'::jsonb ELSE '["raw_material_composition"]'::jsonb END;
  END IF;
  INSERT INTO edda_catalog.source_system_coverage(artifact_key,system_id,tier,status,fields,reasons,selection_policy,completed_at,retained_generation,earliest_observed_at,latest_observed_at,unknown_observation_times)
  SELECT c.artifact_key,v_system,v_tier,v_status,v_fields,v_reasons,'exact-source-system-fields-v1',clock_timestamp(),c.next_generation,
   CASE WHEN v_tier='system_coordinates' THEN CASE WHEN v_x IS NULL THEN NULL ELSE v_time END ELSE min(o.observed_at) END,
   CASE WHEN v_tier='system_coordinates' THEN CASE WHEN v_x IS NULL THEN NULL ELSE v_time END ELSE max(o.observed_at) END,
   CASE WHEN v_tier='system_coordinates' THEN CASE WHEN v_x IS NULL OR v_time IS NULL THEN 1 ELSE 0 END ELSE count(*) FILTER(WHERE o.observed_at IS NULL) END
  FROM edda_catalog.body_catalog k JOIN edda_catalog.body_observation o ON o.body_id=k.id WHERE k.system_id=v_system AND o.artifact_key=c.artifact_key
  ON CONFLICT(artifact_key,system_id,tier) DO UPDATE SET status=EXCLUDED.status,fields=EXCLUDED.fields,reasons=EXCLUDED.reasons,selection_policy=EXCLUDED.selection_policy,completed_at=EXCLUDED.completed_at,retained_generation=EXCLUDED.retained_generation,earliest_observed_at=EXCLUDED.earliest_observed_at,latest_observed_at=EXCLUDED.latest_observed_at,unknown_observation_times=EXCLUDED.unknown_observation_times;
 END LOOP;
 FOREACH v_family IN ARRAY ARRAY['system','body'] LOOP
  IF (v_family='body' AND c.tier='system_coordinates') OR NOT(c.families ? v_family) THEN CONTINUE;END IF;
  INSERT INTO edda_catalog.source_projection_activation(provider,source_snapshot_key,system_id,family,active_revision)
  SELECT c.provider,a.source_snapshot_key,v_system,v_family,max(a.normalizer_revision) FROM edda_catalog.system_source q JOIN edda_catalog.source_artifact a USING(artifact_key)
  WHERE EXISTS(SELECT 1 FROM edda_catalog.source_system_coverage z WHERE z.artifact_key=q.artifact_key AND z.system_id=q.system_id AND z.tier=CASE WHEN v_family='system' THEN 'system_coordinates' ELSE 'body_details' END) AND q.system_id=v_system AND a.provider=c.provider AND a.source_snapshot_key=(SELECT source_snapshot_key FROM edda_catalog.source_artifact WHERE artifact_key=c.artifact_key) AND (coalesce(a.manifest->'projection_families','["system","body"]'::jsonb) ? v_family)
  GROUP BY a.source_snapshot_key
  ON CONFLICT(provider,source_snapshot_key,system_id,family) DO UPDATE SET active_revision=greatest(edda_catalog.source_projection_activation.active_revision,EXCLUDED.active_revision);
 END LOOP;
 PERFORM edda_retention.project_import_system(v_system,c.next_generation);
 INSERT INTO edda_retention.import_tree_node(token,game_body_id,parent_chain) SELECT p_token,k.game_body_id,o.source_parent_chain FROM edda_catalog.body_catalog k JOIN edda_read.latest_body_observation o ON o.body_id=k.id WHERE k.system_id=v_system LIMIT 100001;
 PERFORM edda_retention.validate_import_tree(p_token);
 UPDATE edda_retention.import_session SET merged_systems=merged_systems+1 WHERE token=p_token;
END $$;

CREATE FUNCTION edda_catalog.finish_leased_import(p_token UUID,p_output_sha256 TEXT) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' SET TimeZone='UTC' AS $$
DECLARE c edda_retention.import_session%ROWTYPE;v_all NUMERIC[];v_scope NUMERIC[];v_current JSONB;v_receipt JSONB;v_unknown_systems BIGINT;v_unknown_bodies BIGINT;v_actual TEXT;
BEGIN
 SELECT * INTO STRICT c FROM edda_retention.import_session WHERE token=p_token AND transaction_id=txid_current() AND operator_login=session_user FOR UPDATE;
 IF c.state<>'open' THEN RAISE EXCEPTION 'import already finalized';END IF;
 v_current:=edda_ingestion.catalog_import_claim(c.claim->>'job_id',(c.claim->>'fence')::bigint,c.claim->>'worker_id',c.claim->>'source_id');
 IF v_current IS DISTINCT FROM c.claim THEN RAISE EXCEPTION 'frozen import lease changed';END IF;
 SELECT array_agg(x::numeric ORDER BY x::numeric) INTO v_all FROM jsonb_array_elements_text(c.claim->'source_systems') x;
 SELECT array_agg(x::numeric ORDER BY x::numeric) INTO v_scope FROM jsonb_array_elements_text(c.claim->'systems') x;
 IF p_output_sha256 IS DISTINCT FROM c.claim->>'output_sha256' OR c.scanned_bytes<>(c.claim->>'source_bytes')::bigint OR c.systems<>cardinality(v_all) OR c.bodies<>(c.claim->>'source_bodies')::bigint
 OR NOT(c.source_seen @> v_all AND c.source_seen <@ v_all AND c.selected_seen @> v_scope AND c.selected_seen <@ v_scope)
 THEN RAISE EXCEPTION 'incomplete or changed prepared stream';END IF;
 -- Aggregate only the already bounded raw byte spool, never arbitrary JSON.
 -- The cap bounds this final checksum buffer to 64MiB independently of callers.
 IF (SELECT coalesce(sum(octet_length(raw)),0) FROM edda_retention.import_chunk WHERE token=p_token)<>c.scanned_bytes OR c.scanned_bytes>67108864 THEN RAISE EXCEPTION 'prepared checksum spool changed';END IF;
 SELECT encode(sha256(string_agg(raw,''::bytea ORDER BY record_ordinal,chunk_ordinal)),'hex') INTO v_actual FROM edda_retention.import_chunk WHERE token=p_token;
 IF v_actual IS DISTINCT FROM c.claim->>'output_sha256' THEN RAISE EXCEPTION 'prepared stream digest mismatch';END IF;
 IF c.merged_systems>0 OR NOT c.already_loaded THEN UPDATE edda_catalog.catalog_state SET generation=c.next_generation WHERE singleton;END IF;
 SELECT count(*) FILTER(WHERE entity_kind='system' AND resolved_system_id IS NULL),count(*) FILTER(WHERE entity_kind='body' AND resolved_body_id IS NULL) INTO v_unknown_systems,v_unknown_bodies FROM edda_catalog.unresolved_public_entity WHERE artifact_key=c.artifact_key;
 v_receipt:=jsonb_build_object('artifact_key',c.artifact_key,'already_loaded',c.already_loaded,'rehydrated_systems',c.rehydrated_systems,'audited_systems',c.audited_systems,
 'systems',c.systems,'bodies',c.bodies,'scanned_bytes',c.scanned_bytes,'discarded_systems',c.discarded_systems,'merged_systems',c.merged_systems,'coverage','partial','unresolved_systems',v_unknown_systems,'unresolved_bodies',v_unknown_bodies);
 UPDATE edda_retention.import_session SET state='finished',receipt=v_receipt WHERE token=p_token;RETURN v_receipt;
END $$;

CREATE FUNCTION edda_catalog.import_completion_ready(p_job TEXT,p_fence BIGINT,p_source TEXT,p_receipt JSONB) RETURNS BOOLEAN
LANGUAGE sql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$
 SELECT EXISTS(SELECT 1 FROM edda_retention.import_session WHERE transaction_id=txid_current() AND operator_login=session_user AND state='finished'
 AND claim->>'job_id'=p_job AND (claim->>'fence')::bigint=p_fence AND claim->>'source_id'=p_source AND receipt=p_receipt)
$$;
CREATE FUNCTION edda_retention.validate_import_commit() RETURNS TRIGGER
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE c edda_retention.import_session%ROWTYPE;
BEGIN
 -- SET CONSTRAINTS can normally force deferred triggers early. Refuse that
 -- path (including immediate mode set before begin); this closed service port
 -- publishes only through the plain COMMIT used by its SQLx transaction owner.
 IF pg_catalog.current_query() !~* '^[[:space:]]*COMMIT([[:space:]]+(WORK|TRANSACTION))?[[:space:]]*;?[[:space:]]*$' THEN RAISE EXCEPTION 'public import final validation requires explicit COMMIT';END IF;
 SELECT * INTO c FROM edda_retention.import_session WHERE token=NEW.token;
 IF NOT FOUND THEN RETURN NULL;END IF;
 IF c.transaction_id<>txid_current() OR c.operator_login<>session_user OR c.state<>'finished' OR c.receipt IS NULL THEN RAISE EXCEPTION 'unfinished public import cannot commit';END IF;
 PERFORM edda_ingestion.catalog_import_commit(c.claim,c.receipt);
 DELETE FROM edda_retention.import_session WHERE token=c.token;RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER validate_import_commit AFTER INSERT OR UPDATE ON edda_retention.import_session DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION edda_retention.validate_import_commit();
REVOKE ALL ON ALL FUNCTIONS IN SCHEMA edda_retention FROM PUBLIC;
REVOKE ALL ON FUNCTION edda_catalog.begin_leased_import(text,bigint,text,text,text),edda_catalog.apply_leased_record(uuid,text,text),edda_catalog.finish_leased_import(uuid,text),edda_catalog.import_completion_ready(text,bigint,text,jsonb) FROM PUBLIC;
