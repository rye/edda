-- Owner: edd-commander. Several commanders in one database. Every row gets the
-- commander's profile_id, in the tables now named <name>_all. The views under the
-- old names show one commander: the one that the session chose. The existing
-- functions use those views, so each of them still sees one commander.
-- No journal row is copied; the indexes and foreign keys are built again.
DO $$
DECLARE commander UUID; relation TEXT;
BEGIN
	SELECT id INTO STRICT commander FROM edda_commander.profile;
	FOREACH relation IN ARRAY ARRAY['profile','progress','role_binding','api_authority','artifact','raw_index',
		'receipt_extent','generation','checkpoint','pending_receipt','physical_rebind','generation_policy',
		'parser_upgrade','authority_anchor','authority_transition']
	LOOP
		EXECUTE format('LOCK TABLE edda_commander.%I IN ACCESS EXCLUSIVE MODE',relation);
		EXECUTE format('ALTER TABLE edda_commander.%I RENAME TO %I',relation,relation||'_all');
		IF relation NOT IN('profile','progress','role_binding','api_authority') THEN
			-- A constant default doesn't rewrite the table.
			EXECUTE format('ALTER TABLE edda_commander.%I ADD COLUMN profile_id UUID NOT NULL DEFAULT %L',relation||'_all',commander);
		END IF;
	END LOOP;
END $$;
ALTER TABLE edda_commander.profile_all ADD COLUMN number INTEGER NOT NULL DEFAULT 1 CHECK(number>0);

-- The commander that this session works with. A service login can change the
-- setting, so it must also belong to one of that commander's own roles.
CREATE FUNCTION edda_commander.current_commander() RETURNS UUID
LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$
DECLARE chosen TEXT:=nullif(current_setting('edda.commander',true),''); commander UUID; others BOOLEAN;
BEGIN
	IF chosen IS NULL THEN
		SELECT id,EXISTS(SELECT 1 FROM edda_commander.profile_all o WHERE o.id<>p.id) INTO commander,others FROM edda_commander.profile_all p LIMIT 1;
		IF NOT FOUND THEN RETURN NULL; END IF;
		IF others THEN RAISE EXCEPTION 'this database holds several commanders; name one' USING HINT='Set edda.commander to its profile ID, or pass --commander.'; END IF;
	ELSE
		SELECT id INTO commander FROM edda_commander.profile_all WHERE id::text=chosen;
	END IF;
	IF commander IS NULL OR NOT(edda_commander.operator() OR EXISTS(
		SELECT 1 FROM edda_commander.role_binding_all b,jsonb_each_text(b.roles) r
		WHERE b.profile_id=commander AND r.key IN('ingest','reader','interest') AND pg_has_role(session_user,to_regrole(quote_ident(r.value)),'MEMBER')
	)) THEN
		RAISE EXCEPTION 'the chosen commander is unknown or not permitted for this login';
	END IF;
	RETURN commander;
END $$;
-- Advisory locks are per commander: the lock's name in the high half of the key
-- and the commander's number in the low half.
CREATE FUNCTION edda_commander.lock_key(p_lock INTEGER) RETURNS BIGINT
LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$
	SELECT (p_lock::bigint<<32)|coalesce((SELECT number FROM edda_commander.profile_all WHERE id=edda_commander.current_commander()),0)
$$;
CREATE FUNCTION edda_commander.next_commander_number() RETURNS INTEGER
LANGUAGE sql STABLE SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$ SELECT coalesce(max(number),0)+1 FROM edda_commander.profile_all $$;
ALTER TABLE edda_commander.profile_all ALTER COLUMN number SET DEFAULT edda_commander.next_commander_number();
REVOKE ALL ON FUNCTION edda_commander.current_commander(),edda_commander.lock_key(INTEGER),edda_commander.next_commander_number() FROM PUBLIC;

-- Replace every key by one that contains the commander.
DO $$
DECLARE c RECORD;
BEGIN
	FOR c IN SELECT conrelid::regclass AS relation,conname FROM pg_constraint
		WHERE connamespace='edda_commander'::regnamespace AND contype IN('f','p','u') AND conrelid<>'edda_commander.schema_migration'::regclass
			-- Random IDs that stay unique in the whole database.
			AND conname NOT IN('api_authority_authority_id_key','pending_receipt_token_key')
		ORDER BY contype
	LOOP EXECUTE format('ALTER TABLE %s DROP CONSTRAINT %I',c.relation,c.conname); END LOOP;
END $$;
DROP INDEX edda_commander.one_active_commander_generation;
ALTER TABLE edda_commander.profile_all ADD PRIMARY KEY(id),ADD UNIQUE(commander_id),ADD UNIQUE(number);
ALTER TABLE edda_commander.generation_all ADD PRIMARY KEY(profile_id,id),ADD FOREIGN KEY(profile_id) REFERENCES edda_commander.profile_all(id);
CREATE UNIQUE INDEX one_active_commander_generation ON edda_commander.generation_all(profile_id) WHERE state='active';
ALTER TABLE edda_commander.progress_all ADD PRIMARY KEY(profile_id),ADD FOREIGN KEY(profile_id) REFERENCES edda_commander.profile_all(id),
	ADD FOREIGN KEY(profile_id,active_generation) REFERENCES edda_commander.generation_all(profile_id,id);
ALTER TABLE edda_commander.role_binding_all ADD PRIMARY KEY(profile_id),ADD FOREIGN KEY(profile_id) REFERENCES edda_commander.profile_all(id);
ALTER TABLE edda_commander.api_authority_all ADD PRIMARY KEY(profile_id),ADD FOREIGN KEY(profile_id) REFERENCES edda_commander.profile_all(id),
	ADD FOREIGN KEY(profile_id,generation_id) REFERENCES edda_commander.generation_all(profile_id,id);
ALTER TABLE edda_commander.artifact_all ADD PRIMARY KEY(profile_id,kind,key),ADD UNIQUE(profile_id,receipt_token),ADD FOREIGN KEY(profile_id) REFERENCES edda_commander.profile_all(id);
ALTER TABLE edda_commander.raw_index_all ADD PRIMARY KEY(profile_id,source_sequence),ADD UNIQUE(profile_id,event_id),ADD UNIQUE(profile_id,artifact_kind,artifact_key,record_index);
ALTER TABLE edda_commander.raw_index_all ADD FOREIGN KEY(profile_id,artifact_kind,artifact_key) REFERENCES edda_commander.artifact_all(profile_id,kind,key);
ALTER TABLE edda_commander.receipt_extent_all ADD PRIMARY KEY(profile_id,first_sequence),ADD UNIQUE(profile_id,last_sequence),ADD FOREIGN KEY(profile_id) REFERENCES edda_commander.profile_all(id);
ALTER TABLE edda_commander.checkpoint_all ADD PRIMARY KEY(profile_id,generation_id),ADD FOREIGN KEY(profile_id,generation_id) REFERENCES edda_commander.generation_all(profile_id,id);
ALTER TABLE edda_commander.pending_receipt_all ADD PRIMARY KEY(profile_id),ADD FOREIGN KEY(profile_id) REFERENCES edda_commander.profile_all(id);
ALTER TABLE edda_commander.generation_policy_all ADD PRIMARY KEY(profile_id),ADD FOREIGN KEY(profile_id) REFERENCES edda_commander.profile_all(id);
ALTER TABLE edda_commander.physical_rebind_all ADD PRIMARY KEY(profile_id),ADD FOREIGN KEY(profile_id) REFERENCES edda_commander.profile_all(id),
	ADD CHECK(intent->'previous'->>'profile_id'=profile_id::text AND intent->'next'->>'profile_id'=profile_id::text);
ALTER TABLE edda_commander.parser_upgrade_all ADD PRIMARY KEY(profile_id),ADD FOREIGN KEY(profile_id) REFERENCES edda_commander.profile_all(id),
	ADD CHECK(intent->'previous'->>'profile_id'=profile_id::text AND intent->'next'->>'profile_id'=profile_id::text);
ALTER TABLE edda_commander.authority_anchor_all ADD PRIMARY KEY(profile_id),ADD FOREIGN KEY(profile_id) REFERENCES edda_commander.profile_all(id),
	ADD CHECK((authority->>'profile_id' IS NOT DISTINCT FROM profile_id::text));
ALTER TABLE edda_commander.authority_transition_all ADD PRIMARY KEY(profile_id,ordinal),ADD UNIQUE(profile_id,operation_id),ADD UNIQUE(profile_id,next_generation),
	ADD FOREIGN KEY(profile_id,previous_generation) REFERENCES edda_commander.generation_all(profile_id,id),
	ADD FOREIGN KEY(profile_id,next_generation) REFERENCES edda_commander.generation_all(profile_id,id),
	ADD CHECK((previous->>'profile_id' IS NOT DISTINCT FROM profile_id::text) AND (next->>'profile_id' IS NOT DISTINCT FROM profile_id::text));
ANALYZE edda_commander.raw_index_all,edda_commander.artifact_all;

-- One view per table, under the old name and with the old columns. The subquery
-- finds the commander once for each query. A plain call would run for each row of a join.
DO $$
DECLARE relation REGCLASS; name TEXT; columns TEXT; old_columns TEXT; owner_name TEXT; service RECORD; context TEXT; interest TEXT;
BEGIN
	SELECT roles->>'owner' INTO STRICT owner_name FROM edda_commander.role_binding_all;
	context:=replace(pg_get_viewdef('edda_commander.active_context'::regclass),'_all','');
	interest:=replace(pg_get_viewdef('edda_commander.active_interest'::regclass),'_all','');
	FOR relation,name IN SELECT c.oid::regclass,left(c.relname,-4) FROM pg_class c WHERE c.relnamespace='edda_commander'::regnamespace AND c.relkind='r' AND right(c.relname,4)='_all'
	LOOP
		SELECT string_agg(quote_ident(attname),',' ORDER BY attnum) INTO columns FROM pg_attribute
			WHERE attrelid=relation AND attnum>0 AND NOT attisdropped
				AND (attname<>'profile_id' OR name IN('progress','role_binding','api_authority')) AND (attname<>'number' OR name<>'profile');
		EXECUTE format('CREATE VIEW edda_commander.%I AS SELECT %s FROM %s WHERE %I=(SELECT edda_commander.current_commander())',name,columns,relation,CASE name WHEN 'profile' THEN 'id' ELSE 'profile_id' END);
		IF name<>'profile' THEN EXECUTE format('ALTER TABLE %s ALTER COLUMN profile_id SET DEFAULT edda_commander.current_commander()',relation); END IF;
		-- These three show profile_id, so a caller could write another one.
		IF name IN('progress','role_binding','api_authority') THEN EXECUTE format('ALTER VIEW edda_commander.%I SET(check_option=cascaded)',name); END IF;
		EXECUTE format('REVOKE ALL ON edda_commander.%I FROM PUBLIC',name);
		EXECUTE format('ALTER VIEW edda_commander.%I OWNER TO %I',name,owner_name);
	END LOOP;
	-- Logins read these two directly. The barrier keeps a login's own condition
	-- from seeing a row before the commander is checked.
	EXECUTE 'CREATE OR REPLACE VIEW edda_commander.active_context WITH(security_barrier=true) AS '||context;
	EXECUTE 'CREATE OR REPLACE VIEW edda_commander.active_interest WITH(security_barrier=true) AS '||interest;
	EXECUTE format('ALTER FUNCTION edda_commander.current_commander() OWNER TO %I',owner_name);
	EXECUTE format('ALTER FUNCTION edda_commander.lock_key(INTEGER) OWNER TO %I',owner_name);
	EXECUTE format('ALTER FUNCTION edda_commander.next_commander_number() OWNER TO %I',owner_name);
	FOR service IN SELECT r.key,r.value FROM edda_commander.role_binding_all b,jsonb_each_text(b.roles) r WHERE r.key IN('ingest','reader','interest') LOOP
		EXECUTE format('GRANT EXECUTE ON FUNCTION edda_commander.current_commander() TO %I',service.value);
		IF service.key='ingest' THEN EXECUTE format('GRANT EXECUTE ON FUNCTION edda_commander.lock_key(INTEGER) TO %I',service.value); END IF;
	END LOOP;
END $$;

-- Functions that can't work through a view, and every advisory lock.
DO $$
DECLARE signature TEXT; definition TEXT; old_fragment TEXT; new_fragment TEXT;
BEGIN
	FOR signature,old_fragment,new_fragment IN VALUES
		('save_checkpoint_unchecked(uuid,numeric,numeric,text,bytea,jsonb,integer,integer)',
			'INSERT INTO edda_commander.checkpoint(','INSERT INTO edda_commander.checkpoint_all('),
		('save_checkpoint_unchecked(uuid,numeric,numeric,text,bytea,jsonb,integer,integer)',
			'ON CONFLICT(generation_id)','ON CONFLICT(profile_id,generation_id)'),
		('rebind_prepare(jsonb)','INSERT INTO edda_commander.physical_rebind(','INSERT INTO edda_commander.physical_rebind_all('),
		('rebind_prepare(jsonb)','ON CONFLICT(singleton)','ON CONFLICT(profile_id)'),
		('parser_upgrade_prepare(jsonb)','INSERT INTO edda_commander.parser_upgrade(','INSERT INTO edda_commander.parser_upgrade_all('),
		('parser_upgrade_prepare(jsonb)','ON CONFLICT(singleton)','ON CONFLICT(profile_id)'),
		-- The history of a further commander starts at its first authority.
		('bind_api_authority(uuid,uuid,jsonb)','ON CONFLICT(singleton) DO NOTHING;',
			'ON CONFLICT DO NOTHING; INSERT INTO edda_commander.authority_anchor(singleton,authority) SELECT true,edda_commander.rebind_authority() WHERE NOT EXISTS(SELECT 1 FROM edda_commander.authority_anchor);')
	LOOP
		definition:=pg_get_functiondef(('edda_commander.'||signature)::regprocedure);
		IF (length(definition)-length(replace(definition,old_fragment,'')))/length(old_fragment)<>1 THEN
			RAISE EXCEPTION 'unsupported existing commander function %',signature;
		END IF;
		-- CREATE OR REPLACE preserves the closed functions' ownership and ACLs.
		EXECUTE replace(definition,old_fragment,new_fragment);
	END LOOP;
	FOR signature,definition IN SELECT p.oid::regprocedure::text,pg_get_functiondef(p.oid) FROM pg_proc p WHERE p.pronamespace='edda_commander'::regnamespace AND p.prosrc~'7347819(43|44)'
	LOOP
		new_fragment:=regexp_replace(definition,'pg_advisory_xact_lock\(734781943::(pg_catalog\.)?int8\)','pg_advisory_xact_lock(edda_commander.lock_key(734781943))','g');
		new_fragment:=replace(new_fragment,'l.classid=0 AND l.objid=734781944 AND','((l.classid::bigint<<32)|l.objid::bigint)=edda_commander.lock_key(734781944) AND');
		IF regexp_replace(new_fragment,'lock_key\(7347819(43|44)\)','','g')~'7347819(43|44)' THEN RAISE EXCEPTION 'unsupported existing commander lock in %',signature; END IF;
		EXECUTE new_fragment;
	END LOOP;
	SELECT min(oid::regprocedure::text) INTO signature FROM pg_proc WHERE pronamespace='edda_commander'::regnamespace AND prosrc~'pg_(try_)?advisory|pg_locks' AND prosrc!~'edda_commander\.lock_key\(';
	IF signature IS NOT NULL THEN RAISE EXCEPTION 'unsupported existing commander lock in %',signature; END IF;
	IF EXISTS(SELECT 1 FROM pg_proc WHERE pronamespace='edda_commander'::regnamespace AND prosrc LIKE '%ON CONFLICT(singleton)%') THEN RAISE EXCEPTION 'unsupported existing commander conflict target'; END IF;
END $$;
