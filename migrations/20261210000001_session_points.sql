-- Phase 4: points scored in the latest played session (team + predictions),
-- for the "day winner" and the arrows since the previous session.
ALTER TABLE standings_cache ADD COLUMN session_points REAL NOT NULL DEFAULT 0;
