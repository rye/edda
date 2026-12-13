-- Both planar predicates are indexable. The XY index can serve databases
-- that have yet to build the XZ index.
WITH nearby AS MATERIALIZED (
	SELECT key,data,provenance,
		sqrt(power((data->'coords'->>0)::float8-$2,2)
			+power((data->'coords'->>1)::float8-$3,2)
			+power((data->'coords'->>2)::float8-$4,2)) AS distance
	FROM edda_galaxy.entity
	WHERE world='live' AND kind='system' AND data ? 'coords'
		AND point((data->'coords'->>0)::float8,(data->'coords'->>1)::float8)
			<@ box(point($2-$5,$3-$5),point($2+$5,$3+$5))
		AND point((data->'coords'->>0)::float8,(data->'coords'->>2)::float8)
			<@ box(point($2-$5,$4-$5),point($2+$5,$4+$5))
), matches AS MATERIALIZED (
	SELECT s.key AS system_address,s.data AS system,s.provenance AS system_provenance,
		s.distance,st.key AS market_id,st.data,st.provenance
	FROM nearby s
	CROSS JOIN LATERAL (
		SELECT st.key,st.data,st.provenance FROM edda_galaxy.entity st
		WHERE st.world='live' AND st.kind='station'
			AND st.data->'position'->>'systemAddress'=s.key
			AND jsonb_typeof(st.data->'services')='array'
			AND st.data->'services' ?& $1::text[]
			-- Journal and Spansh spell carrier types differently; only carriers
			-- report docking access, which also covers an unobserved type.
			AND ($10 OR NOT (coalesce(st.data->>'carrierDockingAccess','')<>''
				OR regexp_replace(lower(coalesce(st.data->>'type','')),'[[:space:]_-]','','g')
					IN ('fleetcarrier','drakeclasscarrier','squadroncarrier')))
			AND ($9::float8 IS NULL OR
				CASE WHEN jsonb_typeof(st.data->'distanceToArrival')='number'
					THEN (st.data->>'distanceToArrival')::float8 <= $9 END)
			AND ($7::text IS NULL OR EXISTS (
				SELECT 1 FROM unnest(ARRAY['small','medium','large'])
					WITH ORDINALITY AS pads(size,rank)
				WHERE rank >= array_position(ARRAY['small','medium','large'],$7)
					AND (CASE WHEN jsonb_typeof(st.data->'landingPads'->size)='number'
						THEN (st.data->'landingPads'->>size)::numeric > 0 END
						OR ($8 AND NOT (st.data ? 'landingPads') AND st.data->>'padInferredFromType'=size))
			))
		OFFSET 0
	) st
	WHERE s.distance<=$5
	ORDER BY s.distance,s.key,st.key LIMIT $6
)
SELECT jsonb_build_object(
	'system_address',system_address,'system_name',system->>'name','distance_ly',distance,
	'market_id',market_id,'station_name',data->>'name','station_type',data->>'type',
	'landing_pads',data->'landingPads','pad_inferred_from_type',data->'padInferredFromType',
	-- Inference is stored only while observed counts are missing.
	'pad_basis',CASE WHEN data ? 'landingPads' THEN 'observed'
		WHEN data ? 'padInferredFromType' THEN 'inferred_from_type' END,
	'distance_to_arrival_ls',data->'distanceToArrival','matching_services',to_jsonb($1::text[]),
	'observed_at',(SELECT jsonb_object_agg(label,CASE WHEN data ? field THEN
		provenance->'v'->coalesce((provenance->'x'->>field)::integer,0)->>0 END)
		FROM (VALUES ('name','station_name'),('position','station_position'),
			('type','station_type'),('landingPads','landing_pads'),
			('padInferredFromType','pad_inferred_from_type'),
			('distanceToArrival','distance_to_arrival_ls'),('services','matching_services')
		) AS station_fields(field,label))
		|| (SELECT jsonb_object_agg(label,CASE WHEN system ? field THEN
			system_provenance->'v'->coalesce((system_provenance->'x'->>field)::integer,0)->>0 END)
			FROM (VALUES ('name','system_name'),('coords','system_coordinates'))
				AS system_fields(field,label)),
	'coverage','partial')
FROM matches ORDER BY distance,system_address,market_id
