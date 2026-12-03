-- An admin can revoke an invite link; a revoked link no longer registers anyone.
ALTER TABLE invites ADD COLUMN revoked_at INTEGER;
