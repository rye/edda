-- Anchor 288 five-minute spans to the newest closed minute. A minute
-- ending exactly on a span boundary belongs to the span it completed.
WITH bounds AS (
	SELECT date_trunc('minute', now()) AS finish
), timing AS NOT MATERIALIZED (
	-- Processes built before migration 0059 write the earlier phase names.
	SELECT window_end, source_kind, CASE phase
			WHEN 'baseline_chunk' THEN 'record_chunk'
			WHEN 'baseline_system' THEN 'record_location'
			WHEN 'baseline_maintenance' THEN 'record_maintenance'
			WHEN 'baseline_rebuild_partial' THEN 'record_rebuild_partial'
			WHEN 'baseline_rebuild_full' THEN 'record_rebuild_full'
			ELSE phase
		END AS phase,
		count, rows, errors, max_micros, histogram
	FROM edda_galaxy.write_timing
), latest_dates AS (
	SELECT source_kind, phase, max(window_end) AS window_end
	FROM timing, bounds
	WHERE window_end > finish - interval '7 days' AND window_end <= finish
	GROUP BY source_kind, phase
), samples AS MATERIALIZED (
	SELECT 'latest' AS series, t.window_end AS point_end, t.*
	FROM timing t JOIN latest_dates USING (source_kind, phase, window_end)
	UNION ALL
	SELECT 'trend', date_bin('5 minutes', t.window_end - interval '1 second', b.finish)
		+ interval '5 minutes', t.*
	FROM timing t CROSS JOIN bounds b
	WHERE t.window_end > b.finish - interval '24 hours' AND t.window_end <= b.finish
), totals AS (
	SELECT series, source_kind, phase, point_end, count(DISTINCT window_end) AS minutes,
		sum(count) AS operations, sum(rows) AS rows, sum(errors) AS errors, max(max_micros) AS max_micros
	FROM samples
	GROUP BY series, source_kind, phase, point_end
), buckets AS (
	-- Sum frequencies before computing nearest ranks across processes/minutes.
	-- Most buckets are empty, and an empty one is never the first to reach a rank.
	SELECT series, source_kind, phase, point_end, bucket, sum(frequency) AS frequency
	FROM samples CROSS JOIN LATERAL unnest(histogram) WITH ORDINALITY AS h(frequency, bucket)
	WHERE frequency > 0
	GROUP BY series, source_kind, phase, point_end, bucket
), ranks AS (
	SELECT *, sum(frequency) OVER (
		PARTITION BY series, source_kind, phase, point_end ORDER BY bucket
	) AS cumulative
	FROM buckets
), percentiles AS (
	SELECT t.series, t.source_kind, t.phase, t.point_end,
		min(bound) FILTER (WHERE r.cumulative >= ceil(t.operations * 0.50)) AS p50_micros,
		min(bound) FILTER (WHERE r.cumulative >= ceil(t.operations * 0.90)) AS p90_micros,
		min(bound) FILTER (WHERE r.cumulative >= ceil(t.operations * 0.95)) AS p95_micros,
		min(bound) FILTER (WHERE r.cumulative >= ceil(t.operations * 0.99)) AS p99_micros
	FROM totals t JOIN ranks r USING (series, source_kind, phase, point_end)
	CROSS JOIN LATERAL (
		SELECT CASE WHEN r.bucket = 32 THEN t.max_micros
			ELSE least((1::bigint << (r.bucket - 1)::int) - 1, t.max_micros) END AS bound
	) AS bucket_bounds
	GROUP BY t.series, t.source_kind, t.phase, t.point_end
), points AS (
	SELECT series, source_kind, phase, point_end, jsonb_build_object(
		'window_end', extract(epoch FROM point_end)::bigint,
		'minutes', minutes,
		'operations_per_second', (operations / (60 * minutes))::double precision,
		'rows_per_second', (rows / (60 * minutes))::double precision,
		'errors', errors::text,
		'p50_micros', p50_micros, 'p90_micros', p90_micros, 'p95_micros', p95_micros,
		'p99_micros', p99_micros, 'max_micros', max_micros
	) AS point
	FROM totals JOIN percentiles USING (series, source_kind, phase, point_end)
), phases AS (
	SELECT source_kind, phase,
		(jsonb_agg(point) FILTER (WHERE series = 'latest'))->0 AS latest,
		coalesce(jsonb_agg(point ORDER BY point_end) FILTER (WHERE series = 'trend'), '[]'::jsonb) AS trend
	FROM points GROUP BY source_kind, phase
)
SELECT coalesce(jsonb_agg(to_jsonb(phases) ORDER BY source_kind, phase), '[]'::jsonb)
FROM phases
