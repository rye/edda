jsonb_build_object(
	'landing_pads',st.data->'landingPads',
	'pad_inferred_from_type',st.data->'padInferredFromType',
	'pad_basis',CASE WHEN st.data ? 'landingPads' THEN 'observed'
		WHEN st.data ? 'padInferredFromType' THEN 'inferred_from_type' END,
	'distance_to_arrival_ls',st.data->'distanceToArrival',
	'observed_at',(SELECT jsonb_object_agg(label,CASE WHEN st.data ? field THEN
		st.provenance->'v'->coalesce((st.provenance->'x'->>field)::integer,0)->>0 END)
		FROM (VALUES ('landingPads','landing_pads'),
			('padInferredFromType','pad_inferred_from_type'),
			('distanceToArrival','distance_to_arrival_ls')) AS station_fields(field,label)))
