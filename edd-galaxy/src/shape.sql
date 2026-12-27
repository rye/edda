-- The columns, constraints and indexes of the operational tables. Autovacuum
-- settings tune one store and do not change what it can hold. The table `shard_import`
-- is left over from an earlier importer. `spansh_request` and `tile_job` came later, so
-- the recorded layouts are without them.
WITH relation AS (
	SELECT oid, relname,
		(SELECT array_agg(o ORDER BY n) FROM unnest(reloptions) WITH ORDINALITY AS u(o, n)
			WHERE o NOT LIKE 'autovacuum\_%') AS options
	FROM pg_class
	WHERE relnamespace = $1::regnamespace AND relkind IN ('r', 'p', 'v', 'm')
		AND relname NOT IN ('migration', 'shard_import', 'spansh_request', 'tile_job')
)
SELECT jsonb_build_object(
	'tables', (SELECT jsonb_agg(jsonb_build_array(relname, options) ORDER BY relname) FROM relation),
	'columns', (SELECT jsonb_agg(jsonb_build_array(relname, attname, format_type(atttypid, atttypmod),
			attnotnull, attstorage, pg_get_expr(adbin, adrelid)) ORDER BY relname, attnum)
		FROM relation JOIN pg_attribute ON attrelid = oid
		LEFT JOIN pg_attrdef ON adrelid = attrelid AND adnum = attnum
		WHERE attnum > 0 AND NOT attisdropped),
	'constraints', (SELECT jsonb_agg(jsonb_build_array(relname, conname, pg_get_constraintdef(c.oid))
			ORDER BY relname, conname)
		FROM relation JOIN pg_constraint AS c ON conrelid = relation.oid),
	'indexes', (SELECT jsonb_agg(jsonb_build_array(pg_get_indexdef(indexrelid), indisvalid)
			ORDER BY pg_get_indexdef(indexrelid) COLLATE "C")
		FROM relation JOIN pg_index ON indrelid = oid)
)
