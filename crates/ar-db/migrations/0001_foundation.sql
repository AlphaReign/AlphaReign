-- Phase 1: settings, users, sessions, jobs, log.

CREATE TABLE setting (
    key         TEXT PRIMARY KEY,
    value       TEXT NOT NULL,           -- JSON-encoded value
    updated_at  INTEGER NOT NULL
) STRICT;

CREATE TABLE user (
    id             INTEGER PRIMARY KEY,
    username       TEXT NOT NULL UNIQUE COLLATE NOCASE,
    display_name   TEXT,
    password_hash  TEXT,                 -- NULL for accounts that only sign in through a media server
    role           TEXT NOT NULL CHECK (role IN ('admin', 'user')),
    created_at     INTEGER NOT NULL,
    last_seen_at   INTEGER
) STRICT;

CREATE TABLE session (
    token_hash  TEXT PRIMARY KEY,        -- SHA-256 of the cookie value; the raw token is never stored
    user_id     INTEGER NOT NULL REFERENCES user(id) ON DELETE CASCADE,
    created_at  INTEGER NOT NULL,
    expires_at  INTEGER NOT NULL,
    user_agent  TEXT
) STRICT;
CREATE INDEX session_user ON session(user_id);
CREATE INDEX session_expires ON session(expires_at);

CREATE TABLE job (
    id           INTEGER PRIMARY KEY,
    kind         TEXT NOT NULL,
    payload      TEXT NOT NULL DEFAULT '{}',
    state        TEXT NOT NULL CHECK (state IN ('queued', 'running', 'done', 'failed', 'cancelled')),
    priority     INTEGER NOT NULL DEFAULT 0,   -- higher runs first
    attempts     INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 3,
    run_at       INTEGER NOT NULL,
    started_at   INTEGER,
    finished_at  INTEGER,
    result       TEXT,
    error        TEXT,
    created_at   INTEGER NOT NULL
) STRICT;
CREATE INDEX job_ready ON job(state, run_at, priority);
CREATE INDEX job_kind ON job(kind, state);

CREATE TABLE schedule (
    kind          TEXT PRIMARY KEY,
    interval_secs INTEGER NOT NULL,
    last_run_at   INTEGER,
    next_run_at   INTEGER NOT NULL
) STRICT;

CREATE TABLE log (
    id       INTEGER PRIMARY KEY,
    at       INTEGER NOT NULL,
    level    TEXT NOT NULL,
    source   TEXT NOT NULL,
    message  TEXT NOT NULL
) STRICT;
CREATE INDEX log_at ON log(at);
