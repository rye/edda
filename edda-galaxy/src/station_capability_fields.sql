jsonb_build_object(
	'landing_pads',data->'landingPads','pad_inferred_from_type',data->'padInferredFromType',
	-- Inference is stored only while observed counts are missing.
	'pad_basis',CASE WHEN data ? 'landingPads' THEN 'observed'
		WHEN data ? 'padInferredFromType' THEN 'inferred_from_type' END,
	'distance_to_arrival_ls',data->'distanceToArrival')
