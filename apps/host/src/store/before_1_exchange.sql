CREATE TABLE IF NOT EXISTS fs_home_project_pending (
    exchange INTEGER PRIMARY KEY CHECK (exchange > 0),
    request TEXT NOT NULL CHECK (length(CAST(request AS BLOB)) BETWEEN 1 AND 128),
    project TEXT NOT NULL UNIQUE
        CHECK (length(CAST(project AS BLOB)) BETWEEN 1 AND 128),
    origin TEXT NOT NULL CHECK (length(CAST(origin AS BLOB)) BETWEEN 1 AND 1024),
    target TEXT NOT NULL CHECK (length(CAST(target AS BLOB)) BETWEEN 1 AND 1024),
    mode TEXT NOT NULL CHECK (mode IN ('move', 'copy'))
);
CREATE TABLE IF NOT EXISTS fs_home_project_landing (
    exchange INTEGER PRIMARY KEY CHECK (exchange > 0),
    device INTEGER NOT NULL,
    inode INTEGER NOT NULL,
    made_ns INTEGER
);
