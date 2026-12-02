-- Phase 2: keep the breakdown per part in the standings cache.
ALTER TABLE standings_cache ADD COLUMN team_points REAL NOT NULL DEFAULT 0;
ALTER TABLE standings_cache ADD COLUMN prediction_points REAL NOT NULL DEFAULT 0;
ALTER TABLE standings_cache ADD COLUMN bonus_points REAL NOT NULL DEFAULT 0;
