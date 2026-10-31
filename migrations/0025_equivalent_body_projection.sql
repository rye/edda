-- Catalog owner: exact pre-tier normalized-body equivalence, never a field merge.
-- NULL historical proofs remain conservative until explicit verified reimport.
ALTER TABLE edda_catalog.body_observation ADD COLUMN normalized_body_sha256 TEXT
 CHECK(normalized_body_sha256 IS NULL OR normalized_body_sha256 ~ '^[0-9a-f]{64}$');

CREATE OR REPLACE FUNCTION edda_catalog.apply_leased_record(p_token UUID,p_raw TEXT,p_normalized TEXT) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' SET TimeZone='UTC' AS $$
DECLARE c edda_retention.import_session%ROWTYPE;v_claim JSONB;v_raw JSONB;s JSONB;v_json JSON;
 v_address NUMERIC;v_all NUMERIC[];v_scope NUMERIC[];v_body_count BIGINT;v_system BIGINT;v_name TEXT;v_provider_id TEXT;
 v_time TIMESTAMPTZ;v_x FLOAT8;v_y FLOAT8;v_z FLOAT8;v_position JSONB;v_bound BIGINT;v_alias TEXT;v_tiers BIGINT;v_evicted BOOLEAN;v_legacy BOOLEAN;
 bj JSON;b JSONB;v_record TEXT;v_digest TEXT;v_game NUMERIC;v_body BIGINT;v_body_address NUMERIC;v_body_provider TEXT;v_body_name TEXT;v_arrival FLOAT8;v_temperature FLOAT8;v_body_time TIMESTAMPTZ;v_material RECORD;v_percent FLOAT8;
 v_missing BIGINT:=0;v_tree JSONB;v_details TEXT[]:='{}';v_materials TEXT[]:='{}';v_attrs_unknown BOOLEAN:=false;v_materials_unknown BOOLEAN:=false;v_keys_unknown BOOLEAN:=false;
 v_tier TEXT;v_status TEXT;v_fields JSONB;v_reasons JSONB;v_family TEXT;
 v_full_body_sha256 TEXT;v_body_ordinal INTEGER:=0;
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
   v_full_body_sha256:=encode(sha256(convert_to('normalized-body-v1:'||edda_retention.import_body_shape(v_raw->'system'->'bodies'->v_body_ordinal,'body_materials')::text,'UTF8')),'hex');v_body_ordinal:=v_body_ordinal+1;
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
   INSERT INTO edda_catalog.body_observation(artifact_key,body_id,observed_name,landable,arrival_distance_ls,temperature_k,observed_at,source_parent_chain,materials_supplied,body_type,sub_type,materials_retained,normalized_body_sha256)
   VALUES(c.artifact_key,v_body,v_body_name,(b->>'landable')::boolean,v_arrival,v_temperature,v_body_time,nullif(b->'parents','null'::jsonb),b->'material_percent'<>'null'::jsonb,b->>'body_type',b->>'sub_type',c.tier='body_materials',v_full_body_sha256)
   ON CONFLICT(artifact_key,body_id) DO UPDATE SET normalized_body_sha256=coalesce(edda_catalog.body_observation.normalized_body_sha256,EXCLUDED.normalized_body_sha256),materials_retained=edda_catalog.body_observation.materials_retained OR EXCLUDED.materials_retained,materials_supplied=CASE WHEN EXCLUDED.materials_retained THEN EXCLUDED.materials_supplied ELSE edda_catalog.body_observation.materials_supplied END,body_type=coalesce(edda_catalog.body_observation.body_type,EXCLUDED.body_type),sub_type=coalesce(edda_catalog.body_observation.sub_type,EXCLUDED.sub_type)
   WHERE edda_catalog.body_observation.normalized_body_sha256 IS NULL OR NOT edda_catalog.body_observation.materials_retained OR edda_catalog.body_observation.body_type IS NULL OR edda_catalog.body_observation.sub_type IS NULL;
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

-- Keep the established active-parser/time/snapshot/artifact baseline winner.
-- Retention may only select another complete row with equal original proof.
CREATE OR REPLACE VIEW edda_read.latest_body_observation AS
-- Expose the equal baseline body key so caller body predicates push through
-- DISTINCT ON before the correlated candidate LIMIT; do not scan all bodies.
SELECT chosen.artifact_key,baseline.body_id,chosen.observed_name,chosen.landable,
 chosen.arrival_distance_ls,chosen.temperature_k,chosen.observed_at,
 chosen.source_parent_chain,chosen.materials_supplied,chosen.provider,
 chosen.source_sha256,chosen.body_type,chosen.sub_type,chosen.materials_retained,
 chosen.normalizer_revision,'whole-observation-v3'::text AS reconciliation_version
FROM (
 SELECT DISTINCT ON(o.body_id) o.*,a.provider,a.source_sha256,
        a.source_snapshot_key,a.normalizer_revision
 FROM edda_catalog.body_observation o
 JOIN edda_catalog.body_catalog b ON b.id=o.body_id
 JOIN edda_catalog.source_artifact a USING(artifact_key)
 LEFT JOIN edda_catalog.source_projection_activation p
 ON p.provider=a.provider AND p.source_snapshot_key=a.source_snapshot_key
 AND p.system_id=b.system_id AND p.family='body'
 WHERE (p.active_revision IS NULL OR a.normalizer_revision=p.active_revision)
 AND (coalesce(a.manifest->'projection_families','["system","body"]'::jsonb) ? 'body')
 ORDER BY o.body_id,o.observed_at DESC NULLS LAST,a.source_snapshot_key DESC,o.artifact_key DESC
) baseline
CROSS JOIN LATERAL (
 SELECT o.*,a.provider,a.source_sha256,a.normalizer_revision
 FROM edda_catalog.body_observation o
 JOIN edda_catalog.source_artifact a USING(artifact_key)
 WHERE o.body_id=baseline.body_id
 AND (coalesce(a.manifest->'projection_families','["system","body"]'::jsonb) ? 'body')
 AND (o.artifact_key=baseline.artifact_key OR (
  baseline.normalized_body_sha256 IS NOT NULL
  AND o.normalized_body_sha256=baseline.normalized_body_sha256
  AND a.provider=baseline.provider AND a.source_sha256=baseline.source_sha256
  AND a.source_snapshot_key=baseline.source_snapshot_key
  AND a.normalizer_revision=baseline.normalizer_revision
  AND o.observed_at IS NOT DISTINCT FROM baseline.observed_at
  AND ROW(o.observed_name,o.landable,o.arrival_distance_ls,o.temperature_k,
          o.source_parent_chain,o.body_type,o.sub_type)
   IS NOT DISTINCT FROM ROW(baseline.observed_name,baseline.landable,
          baseline.arrival_distance_ls,baseline.temperature_k,
          baseline.source_parent_chain,baseline.body_type,baseline.sub_type)
 ))
 ORDER BY o.materials_retained DESC,o.artifact_key DESC LIMIT 1
) chosen;

INSERT INTO edda_catalog.reconciliation_policy VALUES(
 'whole-observation-v3',
 'Preserve active-parser/time/snapshot/artifact baseline; prefer retained whole rows only within same provider/snapshot/revision/body/time and identical nonnull normalized-body-v1 pre-tier SHA256 plus null-safe attributes. Unknowns are never coalesced; legacy NULL proofs preserve baseline.'
);
-- A read projection change fences existing cursors and retention plans. Do not
-- change fresh empty catalog semantics; repeated migrate is checksum-idempotent.
DO $$ BEGIN
 IF EXISTS(SELECT 1 FROM edda_catalog.body_observation) THEN
  UPDATE edda_catalog.catalog_state SET generation=generation+1 WHERE singleton;
  PERFORM edda_retention.invalidate_guards();
 END IF;
END $$;

