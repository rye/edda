WITH grids AS (
	SELECT g.*, d.cell_ly AS detail_cell, d.origin_x AS detail_x, d.origin_z AS detail_z,
		d.width AS detail_width, d.height AS detail_height
	FROM jsonb_to_record($1::jsonb) AS g(cell_ly float8, origin_x float8, origin_z float8, width int, height int)
	LEFT JOIN jsonb_to_record($2::jsonb) AS d(cell_ly float8, origin_x float8, origin_z float8, width int, height int) ON true
),
-- Provenance uses fixed-width UTC nanoseconds. Format the thresholds once in
-- the same representation to avoid rounding source clocks to microseconds.
age_edges AS (
	SELECT ARRAY(
		SELECT to_char((transaction_timestamp() AT TIME ZONE 'UTC') - days * interval '24 hours',
			'YYYY-MM-DD"T"HH24:MI:SS.US"000Z"')
		FROM unnest(ARRAY[0,1,7,30,90,365,1095]) WITH ORDINALITY AS edge(days, i)
		ORDER BY i
	) AS clocks
), systems AS (
	SELECT data->>'allegiance' AS allegiance, data->>'primaryEconomy' AS economy,
		CASE WHEN jsonb_typeof(data->'population')='number' AND data->>'population' ~ '^[0-9]{1,20}$'
			THEN (data->>'population')::numeric END AS raw_pop,
		CASE WHEN jsonb_typeof(data->'coords'->0)='number' THEN (data->'coords'->>0)::float8 END AS x,
		CASE WHEN jsonb_typeof(data->'coords'->1)='number' THEN (data->'coords'->>1)::float8 END AS y,
		CASE WHEN jsonb_typeof(data->'coords'->2)='number' THEN (data->'coords'->>2)::float8 END AS z,
		latest
	FROM edda_galaxy.entity
	CROSS JOIN LATERAL (
		SELECT max((stamp->>0) COLLATE "C") AS latest
		FROM jsonb_array_elements(provenance->'v') AS stamp
		-- A plotted route is not an observation of the system.
		WHERE coalesce(stamp->>2,'') NOT LIKE 'route:%'
	) AS clock
	WHERE world='live' AND kind='system'
), bins AS (
	SELECT *,
		CASE WHEN raw_pop <= 18446744073709551615 THEN raw_pop END AS pop,
		CASE WHEN x IS NOT NULL AND y IS NOT NULL AND z IS NOT NULL THEN
			greatest(0, least(width-1, floor((least(x,45000)-origin_x)/cell_ly)))::int END AS gx,
		CASE WHEN x IS NOT NULL AND y IS NOT NULL AND z IS NOT NULL THEN
			greatest(0, least(height-1, floor((z-origin_z)/cell_ly)))::int END AS gz,
		CASE WHEN y IS NOT NULL AND x BETWEEN detail_x AND $3 AND z BETWEEN detail_z AND $4 THEN
			greatest(0, least(detail_width-1, floor((x-detail_x)/detail_cell)))::int END AS dx,
		CASE WHEN y IS NOT NULL AND x BETWEEN detail_x AND $3 AND z BETWEEN detail_z AND $4 THEN
			greatest(0, least(detail_height-1, floor((z-detail_z)/detail_cell)))::int END AS dz,
		CASE WHEN x IS NOT NULL AND y IS NOT NULL AND z IS NOT NULL THEN
			greatest(0, least(399, floor((y+5000)/25)))::int END AS hy,
		CASE
			WHEN latest IS NULL OR latest = '0001-01-01T00:00:00.000000000Z' OR latest > clocks[1] THEN 7
			WHEN latest > clocks[2] THEN 0
			WHEN latest > clocks[3] THEN 1
			WHEN latest > clocks[4] THEN 2
			WHEN latest > clocks[5] THEN 3
			WHEN latest > clocks[6] THEN 4
			WHEN latest > clocks[7] THEN 5
			ELSE 6
		END AS age
	FROM systems CROSS JOIN grids CROSS JOIN age_edges
), labeled AS (
	SELECT *,
		CASE WHEN pop>0 THEN coalesce(nullif(allegiance,''),'(none)') END AS alg,
		CASE WHEN pop>0 THEN coalesce(regexp_replace(economy,'^\$economy_(.*);$','\1'),'(unknown)') END AS eco,
		CASE WHEN pop IS NULL THEN 0 WHEN pop=0 THEN 1 ELSE length(pop::text)+1 END AS bucket
	FROM bins
), grouped AS (
	SELECT CASE
		WHEN grouping(gx)=0 THEN 'galaxy'
		WHEN grouping(dx)=0 THEN 'detail'
		WHEN grouping(hy)=0 THEN 'height'
		WHEN grouping(alg)=0 THEN 'allegiance'
		WHEN grouping(eco)=0 THEN 'economy'
		WHEN grouping(bucket)=0 THEN 'population'
		ELSE 'summary'
	END AS section,
	gx,gz,dx,dz,hy,alg,eco,bucket,
	count(*) AS n, count(*) FILTER (WHERE pop>0) AS populated,
	count(*) FILTER (WHERE pop IS NULL) AS unknown,
	ARRAY[
		count(*) FILTER (WHERE age=0), count(*) FILTER (WHERE age=1),
		count(*) FILTER (WHERE age=2), count(*) FILTER (WHERE age=3),
		count(*) FILTER (WHERE age=4), count(*) FILTER (WHERE age=5),
		count(*) FILTER (WHERE age=6), count(*) FILTER (WHERE age=7)
	] AS ages,
	coalesce(sum(pop),0)::text AS people,
	min(x) FILTER (WHERE gx IS NOT NULL) AS min_x, max(x) FILTER (WHERE gx IS NOT NULL) AS max_x,
	min(y) FILTER (WHERE gx IS NOT NULL) AS min_y, max(y) FILTER (WHERE gx IS NOT NULL) AS max_y,
	min(z) FILTER (WHERE gx IS NOT NULL) AS min_z, max(z) FILTER (WHERE gx IS NOT NULL) AS max_z
	FROM labeled
	GROUP BY GROUPING SETS ((),(gx,gz),(dx,dz),(hy),(alg),(eco),(bucket))
), station_types AS (
	SELECT CASE
		WHEN t IN ('Coriolis','Coriolis Starport') THEN 'Coriolis starport'
		WHEN t IN ('Orbis','Orbis Starport') THEN 'Orbis starport'
		WHEN t IN ('Ocellus','Ocellus Starport') THEN 'Ocellus starport'
		WHEN t IN ('FleetCarrier','Drake-Class Carrier') THEN 'Fleet carrier'
		WHEN t ILIKE '%construction depot%' THEN 'Construction depot'
		ELSE coalesce(nullif(t,''),'(unknown)')
	END AS label
	FROM (SELECT data->>'type' AS t FROM edda_galaxy.entity WHERE world='live' AND kind='station') s
), categories AS (
	SELECT section, coalesce(alg,eco) AS label, n, people
	FROM grouped WHERE alg IS NOT NULL OR eco IS NOT NULL
	UNION ALL
	SELECT 'stations', label, count(*), NULL FROM station_types GROUP BY label
), ranked AS (
	SELECT *, row_number() OVER (PARTITION BY section ORDER BY (octet_length(label)<=128) DESC,n DESC,label COLLATE "C") AS rank
	FROM categories
), lists AS (
	SELECT section, jsonb_agg(
		CASE section
			WHEN 'allegiance' THEN jsonb_build_object('label',label,'systems',n,'population',people)
			WHEN 'economy' THEN jsonb_build_object('label',label,'systems',n)
			ELSE jsonb_build_object('label',label,'count',n)
		END ORDER BY rank
	) FILTER (WHERE rank<=32 AND octet_length(label)<=128) AS items,
	coalesce(sum(n) FILTER (WHERE rank>32 OR octet_length(label)>128),0) AS other,
	bool_or(octet_length(label)>128) AS truncated
	FROM ranked GROUP BY section
), density AS (
	SELECT
		coalesce(jsonb_agg(jsonb_build_array(gx,gz,n,populated,ages) ORDER BY gz,gx)
			FILTER (WHERE section='galaxy' AND gx IS NOT NULL),'[]') AS galaxy,
		coalesce(jsonb_agg(jsonb_build_array(dx,dz,n,populated,ages) ORDER BY dz,dx)
			FILTER (WHERE section='detail' AND dx IS NOT NULL),'[]') AS detail,
		coalesce(jsonb_agg(jsonb_build_array(hy,n,populated) ORDER BY hy)
			FILTER (WHERE section='height' AND hy IS NOT NULL),'[]') AS height,
		coalesce(jsonb_agg(jsonb_build_object('label', CASE bucket
			WHEN 0 THEN 'unknown' WHEN 1 THEN '0' ELSE '1'||repeat('0',bucket-2) END,'systems',n)
			ORDER BY bucket) FILTER (WHERE section='population'),'[]') AS buckets
	FROM grouped
), landmarks AS (
	SELECT coalesce(jsonb_agg(jsonb_build_object('name',name,'x',coords->0,'y',coords->1,'z',coords->2)
		ORDER BY name COLLATE "C"),'[]') AS items
	FROM unnest(ARRAY['Sol','HIP 76875','Shinrarta Dezhra','Achenar','Alioth','Colonia','Sagittarius A*','Deciat']) AS wanted(name)
	CROSS JOIN LATERAL (
		SELECT data->'coords' AS coords
		FROM edda_galaxy.entity
		WHERE world='live' AND kind='system' AND data->>'name'=wanted.name
			AND jsonb_typeof(data->'coords'->0)='number'
			AND jsonb_typeof(data->'coords'->1)='number'
			AND jsonb_typeof(data->'coords'->2)='number'
		ORDER BY (provenance->'v'->coalesce((provenance->'x'->>'name')::int,0)->>0) COLLATE "C" NULLS LAST,
			key COLLATE "C"
		LIMIT 1
	) AS located
), sources AS (
	SELECT CASE
		WHEN source='eddn-live' THEN 'EDDN live'
		WHEN source LIKE 'edgalaxydata:%' THEN 'EDDN archives'
		WHEN source ~ '^[0-9a-f]{64}$' OR lower(source) LIKE 'spansh%' THEN 'Spansh dump'
		WHEN octet_length(source)>128 THEN '(other)'
		ELSE source
	END AS label, count(*) AS observations, count(*) FILTER (WHERE observed_at>now()) AS future_dated,
	min(observed_at) AS first_seen, max(observed_at) AS last_seen,
	bool_or(octet_length(source)>128) AS long_label
	FROM edda_galaxy.evidence GROUP BY 1 ORDER BY observations DESC,1
	LIMIT 129
), days AS (
	SELECT (observed_at AT TIME ZONE 'UTC')::date AS day, count(*) AS observations
	FROM edda_galaxy.evidence WHERE source='eddn-live'
	GROUP BY 1 ORDER BY day DESC LIMIT 4097
), evidence AS (
	SELECT jsonb_build_object(
		'sources',coalesce((SELECT jsonb_agg(jsonb_build_object('label',label,'observations',observations,
			'future_dated',future_dated,'first_seen',to_char(first_seen AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),
			'last_seen',to_char(last_seen AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"')) ORDER BY observations DESC,label COLLATE "C")
			FROM (SELECT * FROM sources LIMIT 128) s),'[]'),
		'eddn_days',coalesce((SELECT jsonb_agg(jsonb_build_array(day,observations) ORDER BY day)
			FROM (SELECT * FROM days LIMIT 4096) d),'[]')
	) AS data,
	(SELECT count(*)>128 OR coalesce(bool_or(long_label),false) FROM sources)
		OR (SELECT count(*)>4096 FROM days) AS truncated
)
SELECT transaction_timestamp()::text, jsonb_build_object(
	'schema',2,'age_reference',to_char(transaction_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'),'systems',summary.n,'populated',summary.populated,'population_unknown',summary.unknown,
	'people',summary.people,
	'bounds',CASE WHEN min_x IS NOT NULL THEN jsonb_build_object(
		'min',jsonb_build_array(min_x,min_y,min_z),'max',jsonb_build_array(max_x,max_y,max_z)) END,
	'galaxy_grid',$1 || jsonb_build_object('cells',density.galaxy),
	'detail_grid',$2 || jsonb_build_object('cells',density.detail),
	'height',jsonb_build_object('bin_ly',25,'origin_y',-5000,'bins',density.height),
	'allegiance',coalesce(a.items,'[]'),'economy',coalesce(e.items,'[]'),'stations',coalesce(s.items,'[]'),
	'population_buckets',density.buckets,'landmarks',landmarks.items,'evidence',evidence.data,
	'other',jsonb_build_object('allegiance',coalesce(a.other,0),'economy',coalesce(e.other,0),'stations',coalesce(s.other,0)),
	'truncated',evidence.truncated OR coalesce(a.truncated,false) OR coalesce(e.truncated,false) OR coalesce(s.truncated,false)
)
FROM grouped summary CROSS JOIN density CROSS JOIN landmarks CROSS JOIN evidence
LEFT JOIN lists a ON a.section='allegiance'
LEFT JOIN lists e ON e.section='economy'
LEFT JOIN lists s ON s.section='stations'
WHERE summary.section='summary'
