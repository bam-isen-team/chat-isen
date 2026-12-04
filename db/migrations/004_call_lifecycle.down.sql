-- =========================================================
-- ChatISEN: migration 004 (down) - restore the 001 calls schema
-- =========================================================
-- end_reason values are dropped: the 001 schema has no column for them.
BEGIN;

DROP INDEX calls_live_started_idx;
DROP INDEX calls_conversation_started_idx;
DROP INDEX calls_conversation_live_uq;

ALTER TABLE calls
    DROP CONSTRAINT calls_status_consistency_check,
    DROP CONSTRAINT calls_ended_after_start_check,
    DROP CONSTRAINT calls_answered_after_start_check,
    DROP CONSTRAINT calls_distinct_participants_check;

ALTER TABLE calls DROP COLUMN end_reason;
DROP TYPE call_end_reason;

ALTER INDEX calls_callee_started_idx RENAME TO calls_callee_created_idx;
ALTER INDEX calls_caller_started_idx RENAME TO calls_caller_created_idx;

ALTER TABLE calls RENAME COLUMN started_at TO created_at;
ALTER TABLE calls RENAME COLUMN answered_at TO started_at;

ALTER TYPE call_status RENAME VALUE 'declined' TO 'rejected';
ALTER TYPE call_status RENAME VALUE 'active'   TO 'ongoing';
ALTER TYPE call_status RENAME VALUE 'ringing'  TO 'pending';
ALTER TYPE call_type   RENAME VALUE 'audio'    TO 'voice';
ALTER TABLE calls ALTER COLUMN status SET DEFAULT 'pending';

-- Same definitions (and generated names) as migration 001.
ALTER TABLE calls ADD CHECK (caller_id IS DISTINCT FROM callee_id OR caller_id IS NULL);
ALTER TABLE calls ADD CHECK (started_at IS NULL OR started_at >= created_at);
ALTER TABLE calls ADD CHECK (ended_at   IS NULL OR ended_at   >= COALESCE(started_at, created_at));
ALTER TABLE calls ADD CHECK (status <> 'ongoing' OR started_at IS NOT NULL);

COMMIT;
