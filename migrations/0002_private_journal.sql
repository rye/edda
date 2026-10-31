-- Owner: edda-private-journal. Optional private mirror; no public catalog writes.
CREATE SCHEMA IF NOT EXISTS edda_private;
REVOKE ALL ON SCHEMA edda_private FROM PUBLIC;

CREATE TABLE edda_private.journal_stream (
    collector_id TEXT NOT NULL CHECK (length(collector_id) BETWEEN 1 AND 128),
    stream_id TEXT NOT NULL CHECK (length(stream_id) BETWEEN 1 AND 128),
    projected_through NUMERIC(20,0) NOT NULL DEFAULT 0
        CHECK (projected_through BETWEEN 0 AND 18446744073709551615),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (collector_id, stream_id)
);

CREATE TABLE edda_private.journal_event (
    collector_id TEXT NOT NULL,
    stream_id TEXT NOT NULL,
    source_sequence NUMERIC(20,0) NOT NULL
        CHECK (source_sequence BETWEEN 1 AND 18446744073709551615),
    event_id TEXT NOT NULL CHECK (event_id ~ '^[0-9a-f]{64}$'),
    file_id TEXT NOT NULL CHECK (length(file_id) BETWEEN 1 AND 256),
    byte_offset NUMERIC(20,0) NOT NULL CHECK (byte_offset BETWEEN 0 AND 18446744073709551615),
    received_at_unix NUMERIC(20,0) NOT NULL CHECK (received_at_unix BETWEEN 0 AND 18446744073709551615),
    archive_record_sha256 TEXT NOT NULL CHECK (archive_record_sha256 ~ '^[0-9a-f]{64}$'),
    raw_bytes BYTEA NOT NULL,
    -- PostgreSQL TEXT cannot represent a literal NUL; raw_bytes always can.
    raw_line TEXT,
    -- JSON, deliberately not JSONB: preserve unknown large numbers/escaped NUL.
    payload JSON,
    parse_status TEXT NOT NULL CHECK (parse_status IN ('json','malformed_json')),
    event_kind TEXT,
    observed_at TEXT,
    projected_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (collector_id, stream_id, source_sequence),
    UNIQUE (collector_id, stream_id, event_id),
    FOREIGN KEY (collector_id, stream_id)
        REFERENCES edda_private.journal_stream(collector_id, stream_id) ON DELETE RESTRICT,
    CHECK ((parse_status = 'json') = (payload IS NOT NULL))
);
CREATE INDEX journal_event_kind ON edda_private.journal_event
    (collector_id, stream_id, event_kind, source_sequence);
REVOKE ALL ON ALL TABLES IN SCHEMA edda_private FROM PUBLIC;

COMMENT ON TABLE edda_private.journal_event IS
    'Private raw-fact mirror. Filesystem journal archive remains replay authority; no automatic expiry or public promotion.';
COMMENT ON COLUMN edda_private.journal_stream.projected_through IS
    'Contiguous durable SQL prefix. Updated in the same transaction as journal facts; never skips a source gap.';
