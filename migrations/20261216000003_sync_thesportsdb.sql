-- The result provider changed from DataSportsAPI to TheSportsDB. Provider ids
-- and the sync's bookkeeping belong to the old provider, so they go; players,
-- matches, results, teams, predictions, bonus answers and accounts stay as
-- they are.
UPDATE players SET external_id = NULL WHERE external_id IS NOT NULL;
UPDATE matches SET external_id = NULL WHERE external_id IS NOT NULL;
DELETE FROM sync_state;
INSERT INTO sync_log (created_at, level, message)
VALUES (
    CAST(strftime('%s', 'now') AS INTEGER),
    'info',
    'Automatische uitslagen komen voortaan van TheSportsDB (gratis). Deelnemers, teams, voorspellingen en uitslagen zijn bewaard.'
);
