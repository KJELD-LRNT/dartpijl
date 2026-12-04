-- When a participant last used the site, also on a remembered (cookie)
-- session. Updated at most every few minutes. Start from the newest session.
ALTER TABLE users ADD COLUMN last_seen_at INTEGER;
UPDATE users SET last_seen_at = (SELECT MAX(s.created_at) FROM sessions s WHERE s.user_id = users.id);
