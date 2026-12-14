-- $1: smallest size in bytes. An index is redundant when another index on the
-- same table has the same access method, storage options and predicate, starts with the same key
-- columns under the same operator classes, collations and options, and holds
-- every included column. Expressions and predicates are compared as stored:
-- pg_get_expr and pg_get_indexdef lock the table, and would wait behind the
-- very locks this collector reports. An index with expressions is matched only
-- when the other one has exactly the same.
WITH candidate AS (
	SELECT /* edda-performance */ i.indexrelid, i.indrelid, c.relam, n.nspname || '.' || c.relname AS name,
		n.nspname || '.' || t.relname AS table_name,
		c.relpages::bigint * current_setting('block_size')::bigint AS bytes,
		coalesce(i.indpred::text, '') AS predicate, coalesce(c.reloptions::text, '') AS options, coalesce(i.indexprs::text, '') AS expressions,
		i.indisunique OR i.indisprimary OR i.indisexclusion OR i.indisreplident
			OR EXISTS (SELECT 1 FROM pg_constraint k WHERE k.conindid = i.indexrelid) AS enforces,
		ARRAY(
			SELECT jsonb_build_array(i.indkey[k - 1], i.indclass[k - 1]::bigint,
				i.indcollation[k - 1]::bigint, i.indoption[k - 1], a.attoptions)
			FROM generate_series(1, i.indnkeyatts) k
			JOIN pg_attribute a ON a.attrelid = i.indexrelid AND a.attnum = k
			ORDER BY k
		) AS keys,
		ARRAY(SELECT i.indkey[k - 1] FROM generate_series(1, i.indnatts) k) AS columns
	FROM pg_index i
	JOIN pg_class c ON c.oid = i.indexrelid AND c.relkind = 'i' AND NOT c.relispartition
	JOIN pg_class t ON t.oid = i.indrelid
	JOIN pg_namespace n ON n.oid = c.relnamespace
	WHERE i.indisvalid AND i.indisready
		AND n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname !~ '^pg_(toast|temp)'
)
SELECT DISTINCT ON (small.bytes, small.name) small.name, small.table_name, small.bytes, big.name AS covered_by
FROM candidate small JOIN candidate big ON big.indrelid = small.indrelid
	AND big.indexrelid <> small.indexrelid AND big.relam = small.relam AND big.predicate = small.predicate
	AND big.options = small.options
	AND small.expressions IN ('', big.expressions)
	AND small.keys = big.keys[1:cardinality(small.keys)] AND small.columns <@ big.columns
WHERE NOT small.enforces AND small.bytes >= $1
	-- Of two identical indexes, report the newer one only.
	AND (big.enforces OR cardinality(big.keys) > cardinality(small.keys)
		OR NOT big.columns <@ small.columns OR big.indexrelid < small.indexrelid)
ORDER BY small.bytes DESC, small.name, cardinality(big.keys), big.name LIMIT 50
