WITH namespaces AS (
	SELECT oid,nspname,nspowner,nspacl FROM pg_namespace WHERE nspname IN ('edda_galaxy_v1','edda_market')
), relations AS (
	SELECT c.*,n.nspname FROM pg_class c JOIN namespaces n ON n.oid=c.relnamespace
), routines AS (
	SELECT p.*,n.nspname FROM pg_proc p JOIN namespaces n ON n.oid=p.pronamespace
), public_acl AS (
	SELECT n.nspname AS object,'schema' AS kind,a.privilege_type FROM namespaces n,
		LATERAL aclexplode(coalesce(n.nspacl,acldefault('n',n.nspowner))) a WHERE a.grantee=0
	UNION ALL
	SELECT c.nspname||'.'||c.relname,'relation',a.privilege_type FROM relations c,
		LATERAL aclexplode(coalesce(c.relacl,acldefault(CASE WHEN c.relkind='S' THEN 'S'::"char" ELSE 'r'::"char" END,c.relowner))) a WHERE a.grantee=0
	UNION ALL
	SELECT p.nspname||'.'||p.proname||'('||pg_get_function_identity_arguments(p.oid)||')','routine',a.privilege_type FROM routines p,
		LATERAL aclexplode(coalesce(p.proacl,acldefault('f',p.proowner))) a WHERE a.grantee=0
	UNION ALL
	SELECT c.nspname||'.'||c.relname||'.'||p.attname,'column',a.privilege_type FROM relations c JOIN pg_attribute p ON p.attrelid=c.oid,
		LATERAL aclexplode(p.attacl) a WHERE a.grantee=0 AND p.attnum>0 AND NOT p.attisdropped
	UNION ALL
	SELECT n.nspname||':'||d.defaclobjtype::text,'default',a.privilege_type FROM pg_default_acl d JOIN namespaces n ON n.oid=d.defaclnamespace,
		LATERAL aclexplode(d.defaclacl) a WHERE a.grantee=0
)
SELECT jsonb_build_object(
	'relations',(SELECT jsonb_agg(jsonb_build_array(nspname,relname,relkind,relpersistence,(SELECT array_agg(o ORDER BY i) FROM unnest(reloptions) WITH ORDINALITY AS u(o,i) WHERE o NOT LIKE 'autovacuum\_%'),relrowsecurity,relforcerowsecurity,relreplident) ORDER BY nspname,relname) FROM relations),
	'columns',(SELECT jsonb_agg(jsonb_build_array(c.nspname,c.relname,a.attname,format_type(a.atttypid,a.atttypmod),a.attnotnull,a.attstorage,a.attcompression,a.attidentity,a.attgenerated,a.attcollation::regcollation::text,pg_get_expr(d.adbin,d.adrelid)) ORDER BY c.nspname,c.relname,a.attnum)
		FROM relations c JOIN pg_attribute a ON a.attrelid=c.oid LEFT JOIN pg_attrdef d ON d.adrelid=c.oid AND d.adnum=a.attnum
		WHERE c.relkind IN ('r','p','v','m') AND a.attnum>0 AND NOT a.attisdropped),
	'constraints',(SELECT jsonb_agg(jsonb_build_array(n.nspname,t.conname,coalesce(c.relname,y.typname),pg_get_constraintdef(t.oid),t.convalidated) ORDER BY n.nspname,coalesce(c.relname,y.typname),t.conname)
		FROM pg_constraint t JOIN namespaces n ON n.oid=t.connamespace LEFT JOIN pg_class c ON c.oid=t.conrelid LEFT JOIN pg_type y ON y.oid=t.contypid),
	'indexes',(SELECT jsonb_agg(jsonb_build_array(c.nspname,c.relname,pg_get_indexdef(c.oid),i.indisvalid,i.indisready,i.indislive) ORDER BY c.nspname,c.relname) FROM relations c JOIN pg_index i ON i.indexrelid=c.oid),
	'views',(SELECT jsonb_agg(jsonb_build_array(nspname,relname,pg_get_viewdef(oid,true)) ORDER BY nspname,relname) FROM relations WHERE relkind IN ('v','m')),
	'rules',(SELECT jsonb_agg(jsonb_build_array(c.nspname,c.relname,r.rulename,pg_get_ruledef(r.oid,true)) ORDER BY c.nspname,c.relname,r.rulename) FROM pg_rewrite r JOIN relations c ON c.oid=r.ev_class),
	'routines',(SELECT jsonb_agg(jsonb_build_array(nspname,proname,pg_get_function_identity_arguments(oid),pg_get_functiondef(oid),prosecdef,proconfig) ORDER BY nspname,proname,pg_get_function_identity_arguments(oid)) FROM routines),
	'triggers',(SELECT jsonb_agg(jsonb_build_array(c.nspname,c.relname,t.tgname,t.tgenabled,pg_get_triggerdef(t.oid,true)) ORDER BY c.nspname,c.relname,t.tgname) FROM pg_trigger t JOIN relations c ON c.oid=t.tgrelid WHERE NOT t.tgisinternal),
	'types',(SELECT jsonb_agg(jsonb_build_array(n.nspname,t.typname,t.typtype,t.typcategory,t.typbasetype::regtype::text,t.typtypmod,t.typnotnull,t.typdefault,t.typcollation::regcollation::text) ORDER BY n.nspname,t.typname) FROM pg_type t JOIN namespaces n ON n.oid=t.typnamespace),
	'enums',(SELECT jsonb_agg(jsonb_build_array(n.nspname,t.typname,e.enumlabel,e.enumsortorder) ORDER BY n.nspname,t.typname,e.enumsortorder) FROM pg_enum e JOIN pg_type t ON t.oid=e.enumtypid JOIN namespaces n ON n.oid=t.typnamespace),
	'sequences',(SELECT jsonb_agg(jsonb_build_array(c.nspname,c.relname,s.seqtypid::regtype::text,s.seqstart,s.seqincrement,s.seqmax,s.seqmin,s.seqcache,s.seqcycle) ORDER BY c.nspname,c.relname) FROM pg_sequence s JOIN relations c ON c.oid=s.seqrelid),
	'policies',(SELECT jsonb_agg(jsonb_build_array(schemaname,tablename,policyname,permissive,roles,cmd,qual,with_check) ORDER BY schemaname,tablename,policyname) FROM pg_policies WHERE schemaname IN ('edda_galaxy_v1','edda_market')),
	'public_acl',(SELECT jsonb_agg(jsonb_build_array(kind,object,privilege_type) ORDER BY kind,object,privilege_type) FROM public_acl),
	'other_objects',(SELECT jsonb_agg(jsonb_build_array(kind,schema,name) ORDER BY kind,schema,name) FROM (
		SELECT 'operator' AS kind,n.nspname AS schema,o.oprname||'('||o.oprleft::regtype::text||','||o.oprright::regtype::text||')' AS name FROM pg_operator o JOIN namespaces n ON n.oid=o.oprnamespace
		UNION ALL SELECT 'collation',n.nspname,c.collname FROM pg_collation c JOIN namespaces n ON n.oid=c.collnamespace
		UNION ALL SELECT 'conversion',n.nspname,c.conname FROM pg_conversion c JOIN namespaces n ON n.oid=c.connamespace
		UNION ALL SELECT 'opclass',n.nspname,c.opcname FROM pg_opclass c JOIN namespaces n ON n.oid=c.opcnamespace
		UNION ALL SELECT 'opfamily',n.nspname,c.opfname FROM pg_opfamily c JOIN namespaces n ON n.oid=c.opfnamespace
		UNION ALL SELECT 'statistics',n.nspname,c.stxname FROM pg_statistic_ext c JOIN namespaces n ON n.oid=c.stxnamespace
	) objects),
	'cube',(SELECT jsonb_build_array(e.extversion,n.nspname) FROM pg_extension e JOIN pg_namespace n ON n.oid=e.extnamespace WHERE e.extname='cube')
)
