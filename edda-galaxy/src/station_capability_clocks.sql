(SELECT jsonb_object_agg(label,CASE WHEN data ? field THEN
	provenance->'v'->coalesce((provenance->'x'->>field)::integer,0)->>0 END)
	FROM (VALUES ('landingPads','landing_pads'),
		('padInferredFromType','pad_inferred_from_type'),
		('distanceToArrival','distance_to_arrival_ls')) AS capability_fields(field,label))
