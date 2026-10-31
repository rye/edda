-- Owner: edda-ingestion. Cache callers use interest ports, not work-table SQL.
ALTER TABLE edda_ingestion.work ADD COLUMN base_priority INTEGER NOT NULL DEFAULT 0 CHECK(base_priority BETWEEN 0 AND 100);
ALTER TABLE edda_ingestion.work ADD COLUMN interest_managed BOOLEAN NOT NULL DEFAULT false;
UPDATE edda_ingestion.work SET base_priority=priority;
CREATE TABLE edda_ingestion.work_interest (
 interest_key TEXT NOT NULL CHECK(length(interest_key)=64),
 job_id TEXT NOT NULL REFERENCES edda_ingestion.work(id),
 priority INTEGER NOT NULL CHECK(priority BETWEEN 0 AND 100),
 expires_at TIMESTAMPTZ NOT NULL,
 PRIMARY KEY(interest_key,job_id)
);
CREATE INDEX work_interest_expiry ON edda_ingestion.work_interest(expires_at);
CREATE INDEX work_interest_job ON edda_ingestion.work_interest(job_id,expires_at);
REVOKE ALL ON ALL TABLES IN SCHEMA edda_ingestion FROM PUBLIC;
