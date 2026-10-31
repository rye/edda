-- Owner: edda-ingestion. Restore review is separate from immutable frozen
-- selection/limits/hash and never creates a live acquisition commitment.
ALTER TABLE edda_ingestion.broad_scan_run
 ADD COLUMN restore_review_required BOOLEAN NOT NULL DEFAULT false,
 ADD COLUMN resume_resource_policy_revision BIGINT CHECK(resume_resource_policy_revision>0),
 ADD CONSTRAINT broad_frozen_plan_logical_bytes CHECK(
  pg_catalog.octet_length(frozen_plan::pg_catalog.text)<=524288
 ),
 ADD CONSTRAINT broad_restore_review_is_inactive CHECK(
  NOT restore_review_required OR
  (state='failed' AND NOT verified_eof AND resume_resource_policy_revision IS NULL)
 );
