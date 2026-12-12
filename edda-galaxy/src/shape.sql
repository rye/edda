SELECT jsonb_build_object(
 'options',(SELECT jsonb_agg(jsonb_build_array(relname,reloptions) ORDER BY relname) FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='edda_galaxy' AND c.relkind='r' AND (CASE WHEN c.relname IN ('import_progress','coverage_snapshot','coverage_import_categories') THEN 44 WHEN c.relname = 'write_timing' THEN 45 ELSE 36 END) = $1),
 'columns',(SELECT jsonb_agg(jsonb_build_array(c.relname,a.attname,format_type(a.atttypid,a.atttypmod),a.attnotnull,a.attstorage,pg_get_expr(d.adbin,d.adrelid)) ORDER BY c.relname,a.attnum)
 FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace JOIN pg_attribute a ON a.attrelid=c.oid
 LEFT JOIN pg_attrdef d ON d.adrelid=c.oid AND d.adnum=a.attnum
 WHERE n.nspname='edda_galaxy' AND c.relkind='r' AND (CASE WHEN c.relname IN ('import_progress','coverage_snapshot','coverage_import_categories') THEN 44 WHEN c.relname = 'write_timing' THEN 45 ELSE 36 END) = $1 AND a.attnum>0 AND NOT a.attisdropped),
 'constraints',(SELECT jsonb_agg(jsonb_build_array(c.relname,t.conname,pg_get_constraintdef(t.oid)) ORDER BY c.relname,t.conname)
 FROM pg_constraint t JOIN pg_class c ON c.oid=t.conrelid JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='edda_galaxy' AND (CASE WHEN c.relname IN ('import_progress','coverage_snapshot','coverage_import_categories') THEN 44 WHEN c.relname = 'write_timing' THEN 45 ELSE 36 END) = $1),
 'indexes',(SELECT jsonb_agg(jsonb_build_array(indexname,indexdef) ORDER BY indexname) FROM pg_indexes WHERE schemaname='edda_galaxy' AND (CASE WHEN tablename IN ('import_progress','coverage_snapshot','coverage_import_categories') THEN 44 WHEN tablename = 'write_timing' THEN 45 ELSE 36 END) = $1))
