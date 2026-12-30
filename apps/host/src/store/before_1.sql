CREATE TABLE IF NOT EXISTS model_project_strategy (
    project TEXT PRIMARY KEY, strategy TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS model_reset_spends (
    id INTEGER PRIMARY KEY AUTOINCREMENT, account INTEGER NOT NULL, key TEXT NOT NULL,
    origin TEXT NOT NULL CHECK(origin IN ('confirmed','one_click','auto')),
    state TEXT NOT NULL CHECK(state IN ('queued','sent','unknown','settled')),
    tries INTEGER NOT NULL DEFAULT 0, held INTEGER, outcome TEXT,
    requested_ms INTEGER NOT NULL, sent_ms INTEGER, settled_ms INTEGER
);
CREATE TABLE IF NOT EXISTS fs_home_project_pending (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    request TEXT NOT NULL CHECK (length(CAST(request AS BLOB)) BETWEEN 1 AND 128),
    exchange INTEGER NOT NULL CHECK (exchange > 0),
    project TEXT NOT NULL CHECK (length(CAST(project AS BLOB)) BETWEEN 1 AND 128),
    origin TEXT NOT NULL CHECK (length(CAST(origin AS BLOB)) BETWEEN 1 AND 1024),
    target TEXT NOT NULL CHECK (length(CAST(target AS BLOB)) BETWEEN 1 AND 1024),
    mode TEXT NOT NULL CHECK (mode IN ('move', 'copy'))
);
CREATE TABLE IF NOT EXISTS fs_home_project_landing (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    exchange INTEGER NOT NULL CHECK (exchange > 0),
    device INTEGER NOT NULL,
    inode INTEGER NOT NULL,
    made_ns INTEGER
);
CREATE TABLE IF NOT EXISTS fs_home_project_end (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    project TEXT NOT NULL CHECK (length(CAST(project AS BLOB)) BETWEEN 1 AND 128),
    code TEXT CHECK (length(code) BETWEEN 1 AND 64),
    at_ms INTEGER NOT NULL
);
