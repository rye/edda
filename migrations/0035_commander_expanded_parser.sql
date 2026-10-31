-- Explicit parser-v3 admission. Existing parser/checkpoint bytes and authority
-- edges are immutable. No activation, service grant, or raw-history rewrite.
DO $$
DECLARE signature TEXT; definition TEXT; old_fragment TEXT; new_fragment TEXT;
BEGIN
 FOR signature,old_fragment,new_fragment IN VALUES
  ('valid_upgrade_intent(jsonb)',
   'p->>''previous_parser'' NOT IN(''1'',''2'')',
   'p->>''previous_parser'' NOT IN(''1'',''2'',''3'')'),
  ('valid_upgrade_intent(jsonb)',
   'p->>''target_parser''<>''2''',
   '(p->>''target_parser'' NOT IN(''2'',''3'') OR (p->>''target_parser'')::integer<(p->>''previous_parser'')::integer)'),
  ('parser_upgrade_assert_proof(jsonb,boolean)',
   'new_g.parser_version<>2',
   'new_g.parser_version<>(p->>''target_parser'')::integer'),
  ('bind_api_authority(uuid,uuid,jsonb)',
   'g.parser_version IN(1,2) AND g.reducer_version=1',
   'g.parser_version IN(1,2,3) AND g.reducer_version=1'),
  ('rebind_assert_proof_legacy28(jsonb,boolean)',
   'g.parser_version NOT IN(1,2) OR g.reducer_version<>1',
   'g.parser_version NOT IN(1,2,3) OR g.reducer_version<>1')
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
 ADD CONSTRAINT authority_transition_previous_parser_check CHECK(previous_parser IN(1,2,3)),
 ADD CONSTRAINT authority_transition_target_parser_check CHECK(target_parser IN(1,2,3));
