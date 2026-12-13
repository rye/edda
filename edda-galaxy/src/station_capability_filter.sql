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
