-- Explicit parser-v5 admission. Existing parser/checkpoint bytes and authority
-- edges are immutable. No activation, service grant, or raw-history rewrite.
DO $$
DECLARE signature TEXT; definition TEXT; old_fragment TEXT; new_fragment TEXT;
BEGIN
	FOR signature,old_fragment,new_fragment IN VALUES
		('valid_upgrade_intent(jsonb)',
			'p->>''previous_parser'' NOT IN(''1'',''2'',''3'',''4'')',
			'p->>''previous_parser'' NOT IN(''1'',''2'',''3'',''4'',''5'')'),
		('valid_upgrade_intent(jsonb)',
			'p->>''target_parser'' NOT IN(''2'',''3'',''4'')',
			'p->>''target_parser'' NOT IN(''2'',''3'',''4'',''5'')'),
		('bind_api_authority(uuid,uuid,jsonb)',
			'g.parser_version IN(1,2,3,4) AND g.reducer_version=1',
			'g.parser_version IN(1,2,3,4,5) AND g.reducer_version=1'),
		('rebind_assert_proof_legacy28(jsonb,boolean)',
			'g.parser_version NOT IN(1,2,3,4) OR g.reducer_version<>1',
			'g.parser_version NOT IN(1,2,3,4,5) OR g.reducer_version<>1')
	LOOP
		definition:=pg_get_functiondef(('edda_commander.'||signature)::regprocedure);
		IF (length(definition)-length(replace(definition,old_fragment,'')))/length(old_fragment)<>1 THEN
			RAISE EXCEPTION 'unsupported existing parser guard in %',signature;
		END IF;
		-- CREATE OR REPLACE preserves the closed functions' ownership and ACLs.
		EXECUTE replace(definition,old_fragment,new_fragment);
	END LOOP;
END $$;
ALTER TABLE edda_commander.authority_transition
	DROP CONSTRAINT authority_transition_previous_parser_check,
	DROP CONSTRAINT authority_transition_target_parser_check,
	ADD CONSTRAINT authority_transition_previous_parser_check CHECK(previous_parser IN(1,2,3,4,5)),
	ADD CONSTRAINT authority_transition_target_parser_check CHECK(target_parser IN(1,2,3,4,5));
