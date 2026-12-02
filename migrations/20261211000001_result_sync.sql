-- Automatic results from DataSportsAPI.

-- Link players and matches to the provider's ids.
ALTER TABLE players ADD COLUMN external_id INTEGER;
ALTER TABLE matches ADD COLUMN external_id INTEGER;
CREATE UNIQUE INDEX players_external_id ON players (tournament_id, external_id) WHERE external_id IS NOT NULL;
CREATE UNIQUE INDEX matches_external_id ON matches (tournament_id, external_id) WHERE external_id IS NOT NULL;

-- Who entered a result: an admin result is never overwritten by the sync.
ALTER TABLE matches ADD COLUMN result_source TEXT CHECK (result_source IS NULL OR result_source IN ('admin', 'sync'));
UPDATE matches SET result_source = 'admin' WHERE status = 'finished';

-- What the sync did, shown to the admin (Dutch messages).
CREATE TABLE sync_log (
    id         INTEGER PRIMARY KEY,
    created_at INTEGER NOT NULL,
    level      TEXT    NOT NULL CHECK (level IN ('info', 'warn', 'error')),
    message    TEXT    NOT NULL
);
CREATE INDEX sync_log_created_at ON sync_log (created_at);

-- Small key/value state: last run, remaining quota, warnings already shown.
CREATE TABLE sync_state (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);
