CREATE TABLE recorded (
	first INTEGER PRIMARY KEY CHECK(first > 0),
	last INTEGER NOT NULL CHECK(last >= first)
);
CREATE TABLE kind (
	id INTEGER PRIMARY KEY,
	schema TEXT NOT NULL,
	event TEXT NOT NULL,
	classification TEXT NOT NULL,
	reason TEXT NOT NULL,
	messages INTEGER NOT NULL DEFAULT 0 CHECK(messages >= 0),
	held INTEGER NOT NULL DEFAULT 0 CHECK(held >= 0),
	held_bytes INTEGER NOT NULL DEFAULT 0 CHECK(held_bytes >= 0),
	last_sequence INTEGER NOT NULL DEFAULT 0,
	last_at INTEGER NOT NULL DEFAULT 0,
	UNIQUE(schema, event, classification, reason)
);
CREATE TABLE held (
	sequence INTEGER PRIMARY KEY CHECK(sequence > 0),
	kind INTEGER NOT NULL REFERENCES kind(id),
	schema TEXT,
	event TEXT,
	classification TEXT NOT NULL,
	reason TEXT,
	bytes INTEGER NOT NULL CHECK(bytes >= 0),
	counted INTEGER NOT NULL CHECK(counted IN (0, 1)),
	recorded_at INTEGER NOT NULL
);
CREATE TABLE anchor (
	id INTEGER PRIMARY KEY CHECK(id = 1),
	sequence INTEGER NOT NULL,
	sha256 BLOB NOT NULL CHECK(length(sha256) = 32)
);
