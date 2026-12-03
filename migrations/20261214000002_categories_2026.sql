-- New category layout (v0.1.4), more choice among seeds 17-32:
--   A seeds 1-8, B 9-16, C 17-24, D 25-32,
--   E unseeded with a Tour Card (was D), F all qualifiers and debutants (was E and F).
-- Only tournaments whose teams are still open change; a locked tournament
-- keeps its categories so no points move afterwards. Saved teams of an open
-- tournament no longer fit the layout and are emptied: everyone picks again.

CREATE TEMP TABLE open_tournaments AS
SELECT id FROM tournaments
WHERE locked = 0 AND deadline_at > CAST(strftime('%s', 'now') AS INTEGER);

DELETE FROM team_picks
WHERE team_id IN (SELECT id FROM teams WHERE tournament_id IN (SELECT id FROM open_tournaments));
DELETE FROM teams WHERE tournament_id IN (SELECT id FROM open_tournaments);

-- Order matters: free E before refilling it, free D before refilling it.
UPDATE players SET category = 'F'
WHERE category = 'E' AND tournament_id IN (SELECT id FROM open_tournaments);
UPDATE players SET category = 'E'
WHERE category = 'D' AND tournament_id IN (SELECT id FROM open_tournaments);
UPDATE players SET category = 'D'
WHERE category = 'C' AND seed BETWEEN 25 AND 32
  AND tournament_id IN (SELECT id FROM open_tournaments);

-- New default factors, only where the old default was still in place.
UPDATE scoring SET value = 1.75
WHERE key = 'team.category_factor.D' AND value = 2.0
  AND tournament_id IN (SELECT id FROM open_tournaments);
UPDATE scoring SET value = 2.0
WHERE key = 'team.category_factor.E' AND value = 2.5
  AND tournament_id IN (SELECT id FROM open_tournaments);

INSERT INTO audit_log (user_id, action, entity, entity_id, details, created_at)
SELECT NULL, 'categories_2026', 'tournament', CAST(id AS TEXT),
       'Nieuwe categorie-indeling; opgeslagen teams geleegd',
       CAST(strftime('%s', 'now') AS INTEGER)
FROM open_tournaments;

DROP TABLE open_tournaments;
