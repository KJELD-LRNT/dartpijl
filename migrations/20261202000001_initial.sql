-- Initial schema for Oche.
--
-- Conventions:
--   * All timestamps are UTC unix seconds (INTEGER).
--   * Points are never stored; they are derived from results. `standings_cache`
--     is a pure cache and can be rebuilt at any time.
--   * Locking (deadlines, match start) is enforced by the server, not the UI.

-- ---------------------------------------------------------------------------
-- Accounts
-- ---------------------------------------------------------------------------

CREATE TABLE users (
    id            INTEGER PRIMARY KEY,
    name          TEXT    NOT NULL,
    email         TEXT    NOT NULL UNIQUE COLLATE NOCASE,
    password_hash TEXT    NOT NULL,
    is_admin      BOOLEAN NOT NULL DEFAULT FALSE,
    created_at    INTEGER NOT NULL
);

CREATE TABLE invites (
    -- Random 32 bytes, hex encoded. Only the SHA-256 hash is stored.
    token_hash   TEXT    PRIMARY KEY NOT NULL,
    created_by   INTEGER REFERENCES users (id) ON DELETE SET NULL,
    max_uses     INTEGER NOT NULL DEFAULT 1 CHECK (max_uses >= 1),
    uses         INTEGER NOT NULL DEFAULT 0 CHECK (uses >= 0),
    grants_admin BOOLEAN NOT NULL DEFAULT FALSE,
    note         TEXT,
    expires_at   INTEGER NOT NULL,
    created_at   INTEGER NOT NULL
);

CREATE TABLE sessions (
    -- SHA-256 hash of the session cookie value.
    id         TEXT    PRIMARY KEY NOT NULL,
    user_id    INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    expires_at INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE INDEX sessions_user_id ON sessions (user_id);
CREATE INDEX sessions_expires_at ON sessions (expires_at);

-- ---------------------------------------------------------------------------
-- Tournament definition
-- ---------------------------------------------------------------------------

CREATE TABLE tournaments (
    id          INTEGER PRIMARY KEY,
    name        TEXT    NOT NULL,
    start_at    INTEGER NOT NULL,
    -- Teams and pre-tournament bonus answers lock at this moment.
    deadline_at INTEGER NOT NULL,
    locked      BOOLEAN NOT NULL DEFAULT FALSE,
    created_at  INTEGER NOT NULL
);

-- Every scoring number is configurable per tournament (key/value), so they
-- can be tuned until the deadline without a deploy.
CREATE TABLE scoring (
    tournament_id INTEGER NOT NULL REFERENCES tournaments (id) ON DELETE CASCADE,
    key           TEXT    NOT NULL,
    value         REAL    NOT NULL,
    PRIMARY KEY (tournament_id, key)
);

CREATE TABLE players (
    id            INTEGER PRIMARY KEY,
    tournament_id INTEGER NOT NULL REFERENCES tournaments (id) ON DELETE CASCADE,
    name          TEXT    NOT NULL,
    country       TEXT,
    seed          INTEGER CHECK (seed IS NULL OR seed >= 1),
    -- A = seeds 1-8 ... F = regional qualifiers / debutants.
    category      TEXT    NOT NULL CHECK (category IN ('A', 'B', 'C', 'D', 'E', 'F')),
    photo_url     TEXT,
    UNIQUE (tournament_id, name)
);

CREATE TABLE matches (
    id            INTEGER PRIMARY KEY,
    tournament_id INTEGER NOT NULL REFERENCES tournaments (id) ON DELETE CASCADE,
    -- 1 = last 128 ... 7 = final.
    round         INTEGER NOT NULL CHECK (round BETWEEN 1 AND 7),
    -- Position within the round, starting at 1.
    slot          INTEGER NOT NULL CHECK (slot >= 1),
    player1_id    INTEGER REFERENCES players (id),
    player2_id    INTEGER REFERENCES players (id),
    best_of       INTEGER NOT NULL CHECK (best_of >= 1 AND best_of % 2 = 1),
    start_at      INTEGER,
    sets1         INTEGER CHECK (sets1 IS NULL OR sets1 >= 0),
    sets2         INTEGER CHECK (sets2 IS NULL OR sets2 >= 0),
    winner_id     INTEGER REFERENCES players (id),
    status        TEXT    NOT NULL DEFAULT 'scheduled'
                          CHECK (status IN ('scheduled', 'live', 'finished')),
    -- The winner advances into this match (knock-out tree).
    next_match_id INTEGER REFERENCES matches (id),
    UNIQUE (tournament_id, round, slot)
);

CREATE INDEX matches_start_at ON matches (tournament_id, start_at);

CREATE TABLE match_stats (
    match_id       INTEGER NOT NULL REFERENCES matches (id) ON DELETE CASCADE,
    player_id      INTEGER NOT NULL REFERENCES players (id),
    count_180      INTEGER NOT NULL DEFAULT 0 CHECK (count_180 >= 0),
    highest_finish INTEGER CHECK (highest_finish IS NULL OR highest_finish BETWEEN 2 AND 170),
    average        REAL,
    nine_darter    BOOLEAN NOT NULL DEFAULT FALSE,
    PRIMARY KEY (match_id, player_id)
);

-- ---------------------------------------------------------------------------
-- Participant input
-- ---------------------------------------------------------------------------

CREATE TABLE teams (
    id            INTEGER PRIMARY KEY,
    user_id       INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    tournament_id INTEGER NOT NULL REFERENCES tournaments (id) ON DELETE CASCADE,
    captain_id    INTEGER REFERENCES players (id),
    submitted_at  INTEGER,
    UNIQUE (user_id, tournament_id)
);

CREATE TABLE team_picks (
    team_id   INTEGER NOT NULL REFERENCES teams (id) ON DELETE CASCADE,
    player_id INTEGER NOT NULL REFERENCES players (id),
    PRIMARY KEY (team_id, player_id)
);

-- Defence in depth: the application validates "2 per category", the database
-- refuses a third pick in the same category.
CREATE TRIGGER team_picks_max_per_category
BEFORE INSERT ON team_picks
WHEN (
    SELECT COUNT(*)
    FROM team_picks tp
    JOIN players p ON p.id = tp.player_id
    WHERE tp.team_id = NEW.team_id
      AND p.category = (SELECT category FROM players WHERE id = NEW.player_id)
) >= 2
BEGIN
    SELECT RAISE(ABORT, 'team_picks: max 2 players per category');
END;

CREATE TABLE predictions (
    user_id    INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    match_id   INTEGER NOT NULL REFERENCES matches (id) ON DELETE CASCADE,
    winner_id  INTEGER NOT NULL REFERENCES players (id),
    -- Exact set score from the winner's perspective, optional.
    sets_winner INTEGER CHECK (sets_winner IS NULL OR sets_winner >= 0),
    sets_loser  INTEGER CHECK (sets_loser IS NULL OR sets_loser >= 0),
    joker      BOOLEAN NOT NULL DEFAULT FALSE,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, match_id)
);

CREATE TABLE bonus_questions (
    id             INTEGER PRIMARY KEY,
    tournament_id  INTEGER NOT NULL REFERENCES tournaments (id) ON DELETE CASCADE,
    -- NULL = pre-tournament question, otherwise the round bonus for that round.
    round          INTEGER CHECK (round IS NULL OR round BETWEEN 1 AND 7),
    question       TEXT    NOT NULL,
    kind           TEXT    NOT NULL CHECK (kind IN ('player', 'number', 'yes_no')),
    points         REAL    NOT NULL,
    closes_at      INTEGER NOT NULL,
    correct_answer TEXT,
    sort_order     INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE bonus_answers (
    question_id INTEGER NOT NULL REFERENCES bonus_questions (id) ON DELETE CASCADE,
    user_id     INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    answer      TEXT    NOT NULL,
    updated_at  INTEGER NOT NULL,
    PRIMARY KEY (question_id, user_id)
);

-- ---------------------------------------------------------------------------
-- Bookkeeping
-- ---------------------------------------------------------------------------

-- Who changed which result: cheap, and settles group-chat disputes.
CREATE TABLE audit_log (
    id         INTEGER PRIMARY KEY,
    user_id    INTEGER REFERENCES users (id) ON DELETE SET NULL,
    action     TEXT    NOT NULL,
    entity     TEXT    NOT NULL,
    entity_id  TEXT,
    details    TEXT,
    created_at INTEGER NOT NULL
);

CREATE INDEX audit_log_created_at ON audit_log (created_at);

-- Rebuildable cache of the standings; never the source of truth.
CREATE TABLE standings_cache (
    tournament_id INTEGER NOT NULL REFERENCES tournaments (id) ON DELETE CASCADE,
    user_id       INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    points        REAL    NOT NULL,
    rank          INTEGER NOT NULL,
    previous_rank INTEGER,
    updated_at    INTEGER NOT NULL,
    PRIMARY KEY (tournament_id, user_id)
);
