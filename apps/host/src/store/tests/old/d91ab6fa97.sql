CREATE TABLE IF NOT EXISTS state (id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL);
INSERT OR IGNORE INTO state VALUES (1, 0);
CREATE TABLE IF NOT EXISTS events (cursor INTEGER PRIMARY KEY, body TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS state_log (
    seq INTEGER PRIMARY KEY,
    revision INTEGER NOT NULL CHECK(revision >= 1),
    aggregate TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(length(kind) BETWEEN 1 AND 64),
    schema INTEGER NOT NULL CHECK(schema >= 1),
    at_ms INTEGER NOT NULL CHECK(at_ms >= 0),
    body BLOB NOT NULL CHECK(length(body) <= 65536));
CREATE INDEX IF NOT EXISTS state_log_plugin_kinds ON state_log(kind, seq) WHERE aggregate = 'plugins';
CREATE TABLE IF NOT EXISTS plugin_records (
    plugin TEXT NOT NULL CHECK(length(plugin) BETWEEN 1 AND 64),
    key TEXT NOT NULL CHECK(length(key) BETWEEN 1 AND 256),
    value BLOB NOT NULL CHECK(length(value) <= 32768),
    put_seq INTEGER NOT NULL CHECK(put_seq >= 1),
    PRIMARY KEY (plugin, key)
) STRICT;
CREATE TABLE IF NOT EXISTS plugin_emit_minutes (
    plugin TEXT NOT NULL CHECK(length(plugin) BETWEEN 1 AND 64),
    minute INTEGER NOT NULL CHECK(minute >= 0),
    count INTEGER NOT NULL CHECK(count BETWEEN 1 AND 600),
    PRIMARY KEY (plugin, minute)
) STRICT, WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS plugin_events_keep_settings (
    singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
    days INTEGER NOT NULL CHECK(days BETWEEN 1 AND 365)
) STRICT;
CREATE TABLE IF NOT EXISTS plugin_events_swept (
    singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
    last_seq INTEGER NOT NULL CHECK(last_seq >= 0),
    owed INTEGER NOT NULL DEFAULT 0 CHECK(owed IN (0, 1))
) STRICT;
CREATE TABLE IF NOT EXISTS questions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    project TEXT NOT NULL CHECK(length(CAST(project AS BLOB)) BETWEEN 1 AND 128),
    key TEXT NOT NULL CHECK(length(CAST(key AS BLOB)) BETWEEN 1 AND 128),
    asker TEXT NOT NULL CHECK(length(CAST(asker AS BLOB)) BETWEEN 1 AND 512),
    question TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('single','multi','text')),
    options_json TEXT NOT NULL,
    recommended TEXT,
    context TEXT,
    status TEXT NOT NULL CHECK(status IN ('pending','answered','dismissed','answered_in_terminal')),
    version INTEGER NOT NULL CHECK(version >= 1),
    answer TEXT,
    created_ms INTEGER NOT NULL CHECK(created_ms >= 0),
    settled_ms INTEGER CHECK(settled_ms IS NULL OR settled_ms >= 0),
    closed_by TEXT CHECK(closed_by IS NULL OR closed_by IN ('asker','replaced','run_ended'))
) STRICT;
CREATE UNIQUE INDEX IF NOT EXISTS questions_pending_key ON questions(project, asker, key) WHERE status = 'pending';
CREATE INDEX IF NOT EXISTS questions_status ON questions(project, status, id);
CREATE INDEX IF NOT EXISTS questions_asker ON questions(project, asker, status);
CREATE TABLE IF NOT EXISTS plugin_cursors (
    plugin TEXT NOT NULL CHECK(length(plugin) BETWEEN 1 AND 64),
    stem TEXT NOT NULL CHECK(length(stem) BETWEEN 1 AND 64),
    seq INTEGER NOT NULL CHECK(seq >= 0),
    skipped INTEGER NOT NULL DEFAULT 0 CHECK(skipped >= 0),
    PRIMARY KEY (plugin, stem)
) STRICT, WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS fs_home_saved (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    path TEXT NOT NULL CHECK (length(CAST(path AS BLOB)) BETWEEN 1 AND 1024)
);
CREATE TABLE IF NOT EXISTS fs_home_pending (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    request TEXT NOT NULL CHECK (length(CAST(request AS BLOB)) BETWEEN 1 AND 128),
    exchange INTEGER NOT NULL CHECK (exchange > 0),
    origin TEXT NOT NULL CHECK (length(CAST(origin AS BLOB)) BETWEEN 1 AND 1024),
    target TEXT NOT NULL CHECK (length(CAST(target AS BLOB)) BETWEEN 1 AND 1024),
    folders TEXT NOT NULL CHECK (length(CAST(folders AS BLOB)) BETWEEN 2 AND 1048576)
);
CREATE TABLE IF NOT EXISTS fs_home_project_moves (
    exchange INTEGER PRIMARY KEY CHECK (exchange > 0),
    request TEXT NOT NULL CHECK (length(CAST(request AS BLOB)) BETWEEN 1 AND 128),
    project TEXT NOT NULL UNIQUE
    CHECK (length(CAST(project AS BLOB)) BETWEEN 1 AND 128),
    origin TEXT NOT NULL CHECK (length(CAST(origin AS BLOB)) BETWEEN 1 AND 1024),
    target TEXT NOT NULL CHECK (length(CAST(target AS BLOB)) BETWEEN 1 AND 1024),
    mode TEXT NOT NULL CHECK (mode IN ('move', 'copy'))
);
CREATE TABLE IF NOT EXISTS fs_home_places (
    name TEXT PRIMARY KEY COLLATE NOCASE
    CHECK (length(CAST(name AS BLOB)) BETWEEN 1 AND 255),
    path TEXT NOT NULL UNIQUE CHECK (length(CAST(path AS BLOB)) BETWEEN 1 AND 1024)
);
CREATE TABLE IF NOT EXISTS fs_home_project_move_marks (
    exchange INTEGER PRIMARY KEY CHECK (exchange > 0),
    device INTEGER NOT NULL,
    inode INTEGER NOT NULL,
    made_ns INTEGER
);
CREATE TABLE IF NOT EXISTS fs_home_project_move_homes (
    exchange INTEGER PRIMARY KEY CHECK (exchange > 0),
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
CREATE TABLE IF NOT EXISTS model_accounts (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    provider TEXT NOT NULL,
    method TEXT NOT NULL,
    name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 384),
    url TEXT,
    model TEXT NOT NULL,
    keyed INTEGER NOT NULL CHECK(keyed IN (0,1)),
    signed_in INTEGER NOT NULL DEFAULT 0 CHECK(signed_in IN (0,1)),
    rank INTEGER CHECK(rank BETWEEN 0 AND 65535),
    reserve_percent INTEGER NOT NULL DEFAULT 0 CHECK(reserve_percent BETWEEN 0 AND 100),
    pin TEXT CHECK(pin IN ('use_last','never_use')),
    five_used REAL, five_resets INTEGER,
    week_used REAL, week_resets INTEGER,
    five_reset_override INTEGER, week_reset_override INTEGER
);
CREATE TABLE IF NOT EXISTS model_pools (
    id TEXT PRIMARY KEY CHECK(length(id) BETWEEN 1 AND 128),
    name TEXT NOT NULL,
    strategy TEXT,
    fallback INTEGER NOT NULL DEFAULT 0 CHECK(fallback IN (0,1)),
    quota TEXT NOT NULL DEFAULT 'bounded_attempt'
);
CREATE TABLE IF NOT EXISTS model_pool_members (
    pool TEXT NOT NULL, position INTEGER NOT NULL, account INTEGER NOT NULL,
    PRIMARY KEY(pool, position), UNIQUE(pool, account)
);
CREATE TABLE IF NOT EXISTS model_pool_projects (
    pool TEXT NOT NULL, project TEXT NOT NULL, PRIMARY KEY(pool, project)
);
CREATE TABLE IF NOT EXISTS model_first_pool (one INTEGER PRIMARY KEY CHECK(one=1));
CREATE TABLE IF NOT EXISTS model_signed_out (account INTEGER PRIMARY KEY);
CREATE TABLE IF NOT EXISTS model_settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS model_usage (
    account INTEGER NOT NULL, hour_ms INTEGER NOT NULL, project TEXT NOT NULL, model TEXT NOT NULL,
    input INTEGER NOT NULL, output INTEGER NOT NULL,
    cache_read INTEGER NOT NULL, cache_write INTEGER NOT NULL, cost_nanos INTEGER NOT NULL,
    PRIMARY KEY(account, hour_ms, project, model)
);
CREATE TABLE IF NOT EXISTS model_limit_polls (
    account INTEGER PRIMARY KEY, five_used REAL, five_resets INTEGER,
    week_used REAL, week_resets INTEGER, code TEXT
);
CREATE TABLE IF NOT EXISTS model_limit_reads (
    account INTEGER PRIMARY KEY, read_ms INTEGER, tried_ms INTEGER,
    next_ms INTEGER NOT NULL DEFAULT 0, asked INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS model_reset_counts (
    account INTEGER PRIMARY KEY, count INTEGER NOT NULL, expires_ms INTEGER,
    read_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS model_reset_spends (
    id INTEGER PRIMARY KEY AUTOINCREMENT, account INTEGER NOT NULL, key TEXT NOT NULL,
    origin TEXT NOT NULL CHECK(origin IN ('confirmed','one_click','auto')),
    state TEXT NOT NULL CHECK(state IN ('queued','sent','unknown','settled')),
    tries INTEGER NOT NULL DEFAULT 0, held INTEGER, outcome TEXT,
    requested_ms INTEGER NOT NULL, sent_ms INTEGER, settled_ms INTEGER,
    pool TEXT, window_ms INTEGER
);
CREATE UNIQUE INDEX IF NOT EXISTS model_reset_spends_open
ON model_reset_spends(account) WHERE state<>'settled';
CREATE TABLE IF NOT EXISTS model_key_steps (
    account INTEGER PRIMARY KEY, step TEXT NOT NULL CHECK(step IN ('save','forget'))
);
CREATE TABLE IF NOT EXISTS model_usage_seen (
    account INTEGER NOT NULL, session TEXT NOT NULL, item TEXT NOT NULL,
    input INTEGER NOT NULL, output INTEGER NOT NULL,
    cache_read INTEGER NOT NULL, cache_write INTEGER NOT NULL, cost_nanos INTEGER NOT NULL,
    PRIMARY KEY(account, session, item)
);
CREATE INDEX IF NOT EXISTS model_usage_seen_item ON model_usage_seen(session, item);
CREATE TABLE IF NOT EXISTS app_plugin_trust (
    name TEXT PRIMARY KEY CHECK(length(name) BETWEEN 1 AND 64),
    sha256 TEXT NOT NULL CHECK(length(sha256) = 64),
    hosts TEXT NOT NULL CHECK(length(hosts) <= 4096),
    trusted_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS app_plugin_state (
    name TEXT PRIMARY KEY CHECK(length(name) BETWEEN 1 AND 64),
    enabled INTEGER NOT NULL CHECK(enabled IN (0, 1))
);
CREATE TABLE IF NOT EXISTS app_plugin_secrets (
    plugin TEXT NOT NULL CHECK(length(plugin) BETWEEN 1 AND 64),
    secret TEXT NOT NULL CHECK(length(secret) BETWEEN 1 AND 64),
    source TEXT NOT NULL CHECK(source IN ('account', 'key')),
    reference TEXT NOT NULL CHECK(length(reference) BETWEEN 1 AND 128),
    PRIMARY KEY (plugin, secret)
);
