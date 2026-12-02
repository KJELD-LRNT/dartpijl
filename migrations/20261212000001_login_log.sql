-- Every login attempt, for the admin's security overview (kept 30 days).
CREATE TABLE login_log (
    id         INTEGER PRIMARY KEY,
    created_at INTEGER NOT NULL,
    email      TEXT    NOT NULL,
    user_id    INTEGER REFERENCES users (id) ON DELETE SET NULL,
    ip         TEXT    NOT NULL,
    outcome    TEXT    NOT NULL CHECK (outcome IN ('ok', 'failed', 'blocked'))
);
CREATE INDEX login_log_created_at ON login_log (created_at);
