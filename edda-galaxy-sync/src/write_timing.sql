INSERT INTO edda_galaxy.write_timing (
	window_start, window_end, process, root, source_kind, phase,
	count, rows, total_micros, max_micros, p50_micros, p95_micros, errors, histogram
)
SELECT to_timestamp($1::bigint), to_timestamp($1::bigint) + interval '60 seconds', $2, $3, $4,
	phase, count, rows, total_micros, max_micros, p50_micros, p95_micros, errors, histogram
FROM jsonb_to_recordset($5) AS sample(
	phase text, count bigint, rows bigint, total_micros bigint, max_micros bigint,
	p50_micros bigint, p95_micros bigint, errors bigint, histogram bigint[]
)
ON CONFLICT (window_start, process, source_kind, phase) DO UPDATE SET
	count = excluded.count, rows = excluded.rows, total_micros = excluded.total_micros,
	max_micros = excluded.max_micros, p50_micros = excluded.p50_micros,
	p95_micros = excluded.p95_micros, errors = excluded.errors, histogram = excluded.histogram
