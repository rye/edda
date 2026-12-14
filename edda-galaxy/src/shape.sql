-- Recorded shapes are compared forever, so every name and definition is
-- reported as it was created. Migration 0059 renamed the system record tables;
-- the mapping below reports their old names. Sort keys stay of type name: text
-- would sort under the database collation and change every recorded order.
WITH relation AS (
 SELECT c.oid,c.relkind,c.relname AS live,
  -- Autovacuum settings tune one store and do not change what it can hold.
  (SELECT array_agg(o ORDER BY n) FROM unnest(c.reloptions) WITH ORDINALITY AS u(o,n) WHERE o NOT LIKE 'autovacuum\_%') AS reloptions,
  c.relname IN ('system_record_chunk','system_record_location') AS renamed,
  (CASE c.relname WHEN 'system_record_chunk' THEN 'baseline_chunk' WHEN 'system_record_location' THEN 'baseline_system' ELSE c.relname::text END)::name AS relname,
  CASE WHEN c.relname IN ('import_progress','coverage_snapshot','coverage_import_categories') THEN 44 WHEN c.relname = 'write_timing' THEN 45 WHEN c.relname = 'shard_import' THEN 47 WHEN c.relname = 'archive_receipt' THEN 48 WHEN c.relname = 'backfill_cursor' THEN 51 WHEN c.relname IN ('maintenance_lease','maintenance_status') THEN 52 WHEN c.relname = 'body_signal' THEN 53 WHEN c.relname = 'body_value' THEN 54 WHEN c.relname = 'backfill_toast_cursor' THEN 56 WHEN c.relname IN ('explorer_generation','explorer_tile') THEN 57 WHEN c.relname IN ('eddn_worker_status','eddn_recent_outcome') THEN 58 WHEN c.relname IN ('query_statement','query_component','query_window','query_window_summary','query_finding','query_collector_status') THEN 60 WHEN c.relname = 'station_stock' THEN 63 WHEN c.relname = 'body_organic' THEN 67 WHEN c.relname = 'body_footfall' THEN 65 ELSE 36 END AS version
 FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='edda_galaxy'
), table_constraint AS (
 SELECT c.relname,c.version,c.renamed,t.conname AS live,
  replace(replace(t.conname::text,'system_record_location','baseline_system'),'system_record_chunk','baseline_chunk')::name AS conname,
  replace(replace(pg_get_constraintdef(t.oid),'system_record_location','baseline_system'),'system_record_chunk','baseline_chunk') AS definition
 FROM pg_constraint t JOIN relation c ON c.oid=t.conrelid
), table_index AS (
 SELECT c.version,c.renamed,i.indexname AS live,
  replace(replace(replace(i.indexname::text,'galaxy_system_record_chunk_','galaxy_baseline_'),'system_record_location','baseline_system'),'system_record_chunk','baseline_chunk')::name AS indexname,
  replace(replace(replace(i.indexdef,'galaxy_system_record_chunk_','galaxy_baseline_'),'system_record_location','baseline_system'),'system_record_chunk','baseline_chunk') AS indexdef
 FROM pg_indexes i JOIN relation c ON c.live=i.tablename WHERE i.schemaname='edda_galaxy'
)
SELECT jsonb_build_object(
 'options',(SELECT jsonb_agg(jsonb_build_array(relname,reloptions) ORDER BY relname) FROM relation WHERE relkind='r' AND version = $1),
 'columns',(SELECT jsonb_agg(jsonb_build_array(c.relname,a.attname,format_type(a.atttypid,a.atttypmod),a.attnotnull,a.attstorage,pg_get_expr(d.adbin,d.adrelid)) ORDER BY c.relname,a.attnum)
 FROM relation c JOIN pg_attribute a ON a.attrelid=c.oid
 LEFT JOIN pg_attrdef d ON d.adrelid=c.oid AND d.adnum=a.attnum
 WHERE c.relkind='r' AND (CASE WHEN c.relname='baseline_system' AND a.attname IN ('source_digest','source_batch') THEN 49 WHEN c.relname='eddn_worker_status' AND a.attname='outcomes' THEN 61 ELSE c.version END) = $1 AND a.attnum>0 AND NOT a.attisdropped),
 'constraints',(SELECT jsonb_agg(jsonb_build_array(relname,conname,definition) ORDER BY relname,conname) FROM table_constraint WHERE (CASE WHEN conname='eddn_worker_status_outcomes_check' THEN 61 ELSE version END) = $1),
 'indexes',(SELECT jsonb_agg(jsonb_build_array(indexname,indexdef) ORDER BY indexname) FROM table_index WHERE version = $1))
-- Version 59 owns the current names, which the mapping above hides: all of them
-- are absent before the rename, and a partly renamed store matches neither
-- state. The online index from 0046 can be built later, so only its old name on
-- a renamed table, or its new name on an old one, is reported.
|| CASE WHEN $1 = 59 THEN jsonb_build_object(
 'names',(SELECT jsonb_agg(jsonb_build_array(kind,name) ORDER BY kind COLLATE "C",name) FROM (
  SELECT 'table' AS kind,live AS name FROM relation WHERE renamed
  UNION ALL SELECT 'constraint',live FROM table_constraint WHERE renamed OR live::text LIKE 'system\_record\_%'
  UNION ALL SELECT 'index',live FROM table_index WHERE CASE WHEN renamed THEN live::text LIKE '%baseline%' OR live IN ('system_record_chunk_pkey','system_record_location_pkey','galaxy_system_record_chunk_fragmented','galaxy_system_record_chunk_unused') ELSE live::text LIKE '%system\_record\_%' END
 ) current_name),
 'views',(SELECT jsonb_agg(jsonb_build_array(live,reloptions,pg_get_viewdef(oid)) ORDER BY live) FROM relation WHERE relkind='v' AND live IN ('baseline_chunk','baseline_system')))
 ELSE '{}'::jsonb END
