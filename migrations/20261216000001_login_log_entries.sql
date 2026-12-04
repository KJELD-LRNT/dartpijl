-- The login log also records the two other ways into an account: registering
-- through an invite (which logs you in) and setting a new password through a
-- reset link. SQLite can't widen a CHECK, so the table is rebuilt.
CREATE TABLE login_log_new (
    id         INTEGER PRIMARY KEY,
    created_at INTEGER NOT NULL,
    email      TEXT    NOT NULL,
    user_id    INTEGER REFERENCES users (id) ON DELETE SET NULL,
    ip         TEXT    NOT NULL,
    outcome    TEXT    NOT NULL CHECK (outcome IN ('ok', 'failed', 'blocked', 'registered', 'reset'))
);
INSERT INTO login_log_new (id, created_at, email, user_id, ip, outcome)
    SELECT id, created_at, email, user_id, ip, outcome FROM login_log;
DROP TABLE login_log;
ALTER TABLE login_log_new RENAME TO login_log;
CREATE INDEX login_log_created_at ON login_log (created_at);

-- Registrations from the last 30 days (the log's retention), from the audit
-- log. Their IP address was not kept.
INSERT INTO login_log (created_at, email, user_id, ip, outcome)
    SELECT a.created_at, u.email, u.id, '', 'registered'
    FROM audit_log a JOIN users u ON u.id = a.user_id
    WHERE a.action = 'register'
      AND a.created_at >= CAST(strftime('%s', 'now') AS INTEGER) - 30 * 86400;
