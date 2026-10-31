-- Owner: edda-catalog. Closed mutation capabilities; no caller SQL is executed.
CREATE FUNCTION edda_retention.invalidate_guards() RETURNS VOID LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
BEGIN
 PERFORM pg_advisory_xact_lock(734781940);
 UPDATE edda_retention.guard_snapshot SET revision=revision+1,complete=false,valid_until=NULL WHERE singleton;
END $$;

CREATE FUNCTION edda_retention.guard_status() RETURNS JSONB LANGUAGE sql SECURITY DEFINER
SET search_path=pg_catalog,pg_temp AS $$
 SELECT jsonb_build_object('revision',revision,'catalog_generation',catalog_generation,'policy_version',policy_version,
 'complete',complete,'valid_until',valid_until::text) FROM edda_retention.guard_snapshot WHERE singleton
$$;

CREATE FUNCTION edda_retention.replace_guards(p_generation BIGINT,p_revision BIGINT,p_policy TEXT,p_seconds INTEGER,p_ids BIGINT[],p_reasons TEXT[])
RETURNS JSONB LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE v_revision BIGINT;v_until TEXT;
BEGIN
 IF p_generation IS NULL OR p_generation<0 OR p_revision IS NULL OR p_revision<0 OR p_policy IS NULL OR p_policy!~'^[A-Za-z0-9_.-]{1,128}$'
 OR p_seconds IS NULL OR p_seconds NOT BETWEEN 1 AND 300 OR p_ids IS NULL OR p_reasons IS NULL
 OR cardinality(p_ids)>100000 OR cardinality(p_ids)<>cardinality(p_reasons)
 OR coalesce(array_ndims(p_ids),1)<>1 OR coalesce(array_ndims(p_reasons),1)<>1
 OR EXISTS(SELECT 1 FROM unnest(p_ids) v WHERE v IS NULL OR v<=0)
 OR EXISTS(SELECT 1 FROM unnest(p_reasons) v WHERE v IS NULL OR v NOT IN ('pin','commander_protected','active_lease'))
 THEN RAISE EXCEPTION 'invalid bounded guard projection';END IF;
 PERFORM pg_advisory_xact_lock(734781940);
 IF (SELECT generation FROM edda_catalog.catalog_state WHERE singleton)<>p_generation THEN RAISE EXCEPTION 'catalog changed while protection was calculated';END IF;
 SELECT revision INTO STRICT v_revision FROM edda_retention.guard_snapshot WHERE singleton FOR UPDATE;
 IF v_revision<>p_revision THEN RAISE EXCEPTION 'protection revision changed';END IF;
 DELETE FROM edda_retention.system_guard;
 INSERT INTO edda_retention.system_guard SELECT DISTINCT * FROM unnest(p_ids,p_reasons);
 UPDATE edda_retention.guard_snapshot SET revision=revision+1,catalog_generation=p_generation,policy_version=p_policy,complete=true,
 valid_until=clock_timestamp()+p_seconds*interval '1 second' WHERE singleton RETURNING valid_until::text INTO v_until;
 RETURN jsonb_build_object('revision',v_revision+1,'catalog_generation',p_generation,'policy_version',p_policy,'valid_until',v_until);
END $$;

CREATE FUNCTION edda_retention.work_rows(p_ids BIGINT[],p_details BOOLEAN,p_limit INTEGER) RETURNS BIGINT
LANGUAGE sql STABLE SET search_path=pg_catalog,pg_temp AS $$
 SELECT count(*) FROM (
  SELECT 1 FROM edda_catalog.body_observation o JOIN edda_catalog.body_catalog b ON b.id=o.body_id WHERE b.system_id=ANY(p_ids) AND (p_details OR o.materials_retained)
  UNION ALL SELECT 1 FROM edda_catalog.body_material_observation o JOIN edda_catalog.body_catalog b ON b.id=o.body_id WHERE b.system_id=ANY(p_ids)
  UNION ALL SELECT 1 FROM edda_catalog.unresolved_material_observation o JOIN edda_catalog.body_catalog b ON b.id=o.body_id WHERE b.system_id=ANY(p_ids)
  UNION ALL SELECT 1 FROM edda_catalog.body_parent_observation WHERE system_id=ANY(p_ids) AND p_details
  UNION ALL SELECT 1 FROM edda_catalog.source_system_coverage WHERE system_id=ANY(p_ids) AND status IN ('partial','complete') AND (tier='body_materials' OR (p_details AND tier='body_details'))
  LIMIT greatest(1,least(p_limit,250001))
 ) bounded
$$;

CREATE FUNCTION edda_retention.plan_eviction(p_ids BIGINT[],p_tier TEXT,p_max_rows INTEGER,p_seconds INTEGER) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' SET TimeZone='UTC' AS $$
DECLARE v_generation BIGINT;v_guard edda_retention.guard_snapshot%ROWTYPE;v_count BIGINT;v_ids BIGINT[];v_eligible BIGINT[];v_protected BIGINT[];v_rows BIGINT;v_id TEXT;v_until TEXT;
BEGIN
 IF p_ids IS NULL OR cardinality(p_ids) NOT BETWEEN 1 AND 100 OR coalesce(array_ndims(p_ids),1)<>1
 OR EXISTS(SELECT 1 FROM unnest(p_ids) v WHERE v IS NULL OR v<=0)
 OR p_tier IS NULL OR p_tier NOT IN ('body_details','body_materials') OR p_max_rows IS NULL OR p_max_rows NOT BETWEEN 1 AND 250000
 OR p_seconds IS NULL OR p_seconds NOT BETWEEN 1 AND 300 THEN RAISE EXCEPTION 'invalid bounded eviction plan';END IF;
 PERFORM pg_advisory_xact_lock(734781940);
 SELECT generation INTO STRICT v_generation FROM edda_catalog.catalog_state WHERE singleton;
 SELECT * INTO STRICT v_guard FROM edda_retention.guard_snapshot WHERE singleton FOR UPDATE;
 IF NOT v_guard.complete OR v_guard.catalog_generation IS DISTINCT FROM v_generation OR v_guard.valid_until IS NULL OR v_guard.valid_until<=clock_timestamp() OR v_guard.policy_version IS NULL
 THEN RAISE EXCEPTION 'complete current protection unavailable; eviction refused';END IF;
 SELECT count(*) INTO v_count FROM (SELECT 1 FROM edda_retention.eviction_plan LIMIT 1024) bounded;
 IF v_count>=1024 THEN RAISE EXCEPTION 'retention plan history capacity reached';END IF;
 SELECT array_agg(DISTINCT v ORDER BY v) INTO v_ids FROM unnest(p_ids) v;
 SELECT count(*) INTO v_count FROM edda_catalog.system_catalog WHERE id=ANY(v_ids);
 IF v_count<>cardinality(v_ids) THEN RAISE EXCEPTION 'unknown system ID in eviction plan';END IF;
 SELECT coalesce(array_agg(id ORDER BY id) FILTER(WHERE protected),'{}'::bigint[]),coalesce(array_agg(id ORDER BY id) FILTER(WHERE NOT protected),'{}'::bigint[])
 INTO v_protected,v_eligible FROM (SELECT s.id,EXISTS(SELECT 1 FROM edda_retention.system_guard g WHERE g.system_id=s.id) AS protected FROM edda_catalog.system_catalog s WHERE s.id=ANY(v_ids)) classified;
 v_rows:=edda_retention.work_rows(v_eligible,p_tier='body_details',p_max_rows+1);
 IF v_rows>p_max_rows THEN RAISE EXCEPTION 'eviction plan exceeds row budget';END IF;
 v_id:=gen_random_uuid()::text;
 INSERT INTO edda_retention.eviction_plan(id,catalog_generation,protection_revision,policy_version,tier,max_rows,estimated_rows,expires_at)
 VALUES(v_id,v_generation,v_guard.revision,v_guard.policy_version,p_tier,p_max_rows,v_rows,least(v_guard.valid_until,clock_timestamp()+p_seconds*interval '1 second')) RETURNING expires_at::text INTO v_until;
 INSERT INTO edda_retention.eviction_item SELECT v_id,unnest(v_eligible);
 RETURN jsonb_build_object('plan_id',v_id,'catalog_generation',v_generation,'protection_revision',v_guard.revision,'policy_version',v_guard.policy_version,'tier',p_tier,
 'system_ids',v_eligible,'protected_system_ids',v_protected,'estimated_rows',v_rows,'max_rows',p_max_rows,'expires_at',v_until,'dry_run',true);
END $$;

CREATE FUNCTION edda_retention.execute_eviction(p_id UUID,p_expected_generation BIGINT) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE v_plan edda_retention.eviction_plan%ROWTYPE;v_guard edda_retention.guard_snapshot%ROWTYPE;v_generation BIGINT;v_ids BIGINT[];v_rows BIGINT;v_result BIGINT;
BEGIN
 IF p_id IS NULL OR p_expected_generation IS NULL OR p_expected_generation<0 THEN RAISE EXCEPTION 'invalid eviction plan reference';END IF;
 PERFORM pg_advisory_xact_lock(734781940);
 SELECT * INTO STRICT v_plan FROM edda_retention.eviction_plan WHERE id=p_id::text FOR UPDATE;
 IF v_plan.catalog_generation<>p_expected_generation THEN RAISE EXCEPTION 'plan generation argument mismatch';END IF;
 IF v_plan.state='complete' THEN RETURN jsonb_build_object('plan_id',p_id::text,'already_complete',true,'affected_rows',v_plan.affected_rows,'catalog_generation',v_plan.resulting_generation);END IF;
 IF v_plan.expires_at<=clock_timestamp() THEN RAISE EXCEPTION 'eviction plan expired';END IF;
 SELECT generation INTO STRICT v_generation FROM edda_catalog.catalog_state WHERE singleton;
 IF v_generation<>p_expected_generation THEN RAISE EXCEPTION 'catalog changed; replan eviction';END IF;
 SELECT * INTO STRICT v_guard FROM edda_retention.guard_snapshot WHERE singleton FOR UPDATE;
 IF NOT v_guard.complete OR v_guard.catalog_generation IS DISTINCT FROM v_generation OR v_guard.valid_until IS NULL OR v_guard.valid_until<=clock_timestamp()
 OR v_guard.revision<>v_plan.protection_revision OR v_guard.policy_version IS DISTINCT FROM v_plan.policy_version THEN RAISE EXCEPTION 'protection changed or unavailable; replan eviction';END IF;
 SELECT coalesce(array_agg(system_id ORDER BY system_id),'{}'::bigint[]) INTO v_ids FROM edda_retention.eviction_item WHERE plan_id=p_id::text;
 IF cardinality(v_ids)>100 THEN RAISE EXCEPTION 'saved plan exceeds system budget';END IF;
 IF EXISTS(SELECT 1 FROM edda_retention.system_guard WHERE system_id=ANY(v_ids)) THEN RAISE EXCEPTION 'planned system is protected';END IF;
 v_rows:=edda_retention.work_rows(v_ids,v_plan.tier='body_details',v_plan.max_rows::integer+1);
 IF v_rows>v_plan.max_rows THEN RAISE EXCEPTION 'eviction exceeds current row budget';END IF;
 IF v_rows>0 THEN
  IF v_plan.tier='body_details' THEN
   DELETE FROM edda_catalog.body_observation o USING edda_catalog.body_catalog b WHERE o.body_id=b.id AND b.system_id=ANY(v_ids);
  ELSE
   DELETE FROM edda_catalog.body_material_observation o USING edda_catalog.body_catalog b WHERE o.body_id=b.id AND b.system_id=ANY(v_ids);
   DELETE FROM edda_catalog.unresolved_material_observation o USING edda_catalog.body_catalog b WHERE o.body_id=b.id AND b.system_id=ANY(v_ids);
   UPDATE edda_catalog.body_observation o SET materials_retained=false FROM edda_catalog.body_catalog b WHERE o.body_id=b.id AND b.system_id=ANY(v_ids) AND o.materials_retained;
  END IF;
  UPDATE edda_catalog.source_system_coverage SET status='evicted',reasons='["detail_evicted"]'::jsonb,retained_generation=v_generation+1
   WHERE system_id=ANY(v_ids) AND status IN ('partial','complete') AND (tier='body_materials' OR (v_plan.tier='body_details' AND tier='body_details'));
  UPDATE edda_catalog.catalog_state SET generation=generation+1 WHERE singleton;
 END IF;
 v_result:=v_generation+CASE WHEN v_rows>0 THEN 1 ELSE 0 END;
 UPDATE edda_retention.eviction_plan SET state='complete',affected_rows=v_rows,resulting_generation=v_result WHERE id=p_id::text;
 RETURN jsonb_build_object('plan_id',p_id::text,'already_complete',false,'affected_rows',v_rows,'catalog_generation',v_result,'permanent_identities_preserved',true);
END $$;

CREATE FUNCTION edda_retention.prune_plan_history(p_age INTEGER,p_limit INTEGER,p_dry_run BOOLEAN) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE v_ids TEXT[];
BEGIN
 IF p_age IS NULL OR p_age NOT BETWEEN 3600 AND 2592000 OR p_limit IS NULL OR p_limit NOT BETWEEN 1 AND 256 OR p_dry_run IS NULL THEN RAISE EXCEPTION 'invalid bounded history prune';END IF;
 IF NOT p_dry_run THEN PERFORM pg_advisory_xact_lock(734781940);END IF;
 SELECT coalesce(array_agg(id ORDER BY created_at,id),'{}'::text[]) INTO v_ids FROM
 (SELECT id,created_at FROM edda_retention.eviction_plan WHERE created_at<clock_timestamp()-p_age*interval '1 second' AND (state='complete' OR expires_at<=clock_timestamp()) ORDER BY created_at,id LIMIT p_limit) bounded;
 IF NOT p_dry_run THEN DELETE FROM edda_retention.eviction_plan WHERE id=ANY(v_ids);END IF;
 RETURN jsonb_build_object('dry_run',p_dry_run,'candidate_plan_ids',v_ids,'removed_plans',CASE WHEN p_dry_run THEN 0 ELSE cardinality(v_ids) END,'minimum_age_seconds',p_age,'limit',p_limit);
END $$;

CREATE FUNCTION edda_retention.invalidate_guard_trigger() RETURNS TRIGGER LANGUAGE plpgsql SECURITY DEFINER
SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
BEGIN PERFORM edda_retention.invalidate_guards();RETURN NULL;END $$;

REVOKE ALL ON ALL FUNCTIONS IN SCHEMA edda_retention FROM PUBLIC;
