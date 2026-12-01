-- Phase 1: configurable team size and richer bonus questions.

-- The number of picks per category comes from the scoring table
-- (`team.picks_per_category`, default 2) instead of a hard-coded 2.
DROP TRIGGER team_picks_max_per_category;

CREATE TRIGGER team_picks_max_per_category
BEFORE INSERT ON team_picks
WHEN (
    SELECT COUNT(*)
    FROM team_picks tp
    JOIN players p ON p.id = tp.player_id
    WHERE tp.team_id = NEW.team_id
      AND p.category = (SELECT category FROM players WHERE id = NEW.player_id)
) >= COALESCE((
    SELECT CAST(s.value AS INTEGER)
    FROM scoring s
    JOIN teams t ON t.tournament_id = s.tournament_id
    WHERE t.id = NEW.team_id AND s.key = 'team.picks_per_category'
), 2)
BEGIN
    SELECT RAISE(ABORT, 'team_picks: too many players in this category');
END;

-- Picks must belong to the team's tournament.
CREATE TRIGGER team_picks_same_tournament
BEFORE INSERT ON team_picks
WHEN (SELECT tournament_id FROM players WHERE id = NEW.player_id)
  <> (SELECT tournament_id FROM teams WHERE id = NEW.team_id)
BEGIN
    SELECT RAISE(ABORT, 'team_picks: player from another tournament');
END;

-- Bonus questions are still empty, so they can be rebuilt with the new
-- question kinds and scoring rules.
DROP TABLE bonus_answers;
DROP TABLE bonus_questions;

CREATE TABLE bonus_questions (
    id             INTEGER PRIMARY KEY,
    tournament_id  INTEGER NOT NULL REFERENCES tournaments (id) ON DELETE CASCADE,
    -- NULL = pre-tournament question, otherwise the round bonus for that round.
    round          INTEGER CHECK (round IS NULL OR round BETWEEN 1 AND 7),
    -- Stable identifier for the built-in questions (e.g. 'champion').
    code           TEXT,
    question       TEXT    NOT NULL,
    kind           TEXT    NOT NULL
                           CHECK (kind IN ('player', 'two_players', 'number', 'yes_no')),
    -- exact: points for a correct answer (per correct player for two_players).
    -- closest: `points` for the closest answer(s), `points_near` within `margin`.
    rule           TEXT    NOT NULL DEFAULT 'exact' CHECK (rule IN ('exact', 'closest')),
    points         REAL    NOT NULL,
    points_near    REAL,
    margin         INTEGER,
    closes_at      INTEGER NOT NULL,
    -- Same encoding as bonus_answers.answer.
    correct_answer TEXT,
    sort_order     INTEGER NOT NULL DEFAULT 0,
    UNIQUE (tournament_id, code)
);

CREATE TABLE bonus_answers (
    question_id INTEGER NOT NULL REFERENCES bonus_questions (id) ON DELETE CASCADE,
    user_id     INTEGER NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    -- player: "<player id>", two_players: "<id>,<id>", number: "<int>",
    -- yes_no: "yes" | "no".
    answer      TEXT    NOT NULL,
    updated_at  INTEGER NOT NULL,
    PRIMARY KEY (question_id, user_id)
);
