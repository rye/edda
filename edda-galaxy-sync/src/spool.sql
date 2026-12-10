PRAGMA application_id = 1162105138;
PRAGMA user_version = 2;
CREATE TABLE IF NOT EXISTS queue_meta (
	id INTEGER PRIMARY KEY CHECK(id = 1),
	next_sequence INTEGER NOT NULL CHECK(next_sequence > 0),
	record_count INTEGER NOT NULL CHECK(record_count >= 0),
	logical_bytes INTEGER NOT NULL CHECK(logical_bytes >= 0)
);
INSERT OR IGNORE INTO queue_meta VALUES(1, 1, 0, 0);
CREATE TABLE IF NOT EXISTS messages (
	sequence INTEGER PRIMARY KEY CHECK(sequence > 0),
	payload BLOB NOT NULL,
	sha256 BLOB NOT NULL CHECK(length(sha256) = 32),
	captured_at INTEGER NOT NULL
);
CREATE TRIGGER IF NOT EXISTS queue_insert AFTER INSERT ON messages BEGIN
	UPDATE queue_meta SET record_count = record_count + 1,
		logical_bytes = logical_bytes + length(NEW.payload) WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS queue_delete AFTER DELETE ON messages BEGIN
	UPDATE queue_meta SET record_count = record_count - 1,
		logical_bytes = logical_bytes - length(OLD.payload) WHERE id = 1;
END;
CREATE TABLE IF NOT EXISTS quarantine (
	sequence INTEGER PRIMARY KEY,
	payload BLOB NOT NULL,
	sha256 BLOB NOT NULL CHECK(length(sha256) = 32),
	error_json TEXT NOT NULL
);
