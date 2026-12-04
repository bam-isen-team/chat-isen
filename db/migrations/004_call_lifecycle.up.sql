-- =========================================================
-- ChatISEN: migration 004 (up) - 1-to-1 call lifecycle
-- =========================================================
-- Evolves the `calls` table created by migration 001 for the audio/video
-- call signaling issue:
--   * domain vocabulary: audio|video and ringing|active|declined|missed|ended;
--   * timestamps: started_at (ringing began), answered_at, ended_at;
--   * end_reason recorded for every finished call;
--   * consistency constraints between status, timestamps and end_reason;
--   * at most one ringing/active call per conversation.
-- SDP payloads and ICE candidates are never stored: only call metadata.
-- The "one live call per user" rule spans conversations and is enforced by
-- the backend with transaction-scoped advisory locks on both users.
BEGIN;

-- ---------- vocabulary ----------
ALTER TYPE call_type   RENAME VALUE 'voice'    TO 'audio';
ALTER TYPE call_status RENAME VALUE 'pending'  TO 'ringing';
ALTER TYPE call_status RENAME VALUE 'ongoing'  TO 'active';
ALTER TYPE call_status RENAME VALUE 'rejected' TO 'declined';

CREATE TYPE call_end_reason AS ENUM (
    'hangup',        -- a participant hung up (or the caller cancelled while ringing)
    'declined',      -- the callee refused the invitation
    'timeout',       -- nobody answered before the ringing delay elapsed
    'disconnected',  -- a participant lost every connection beyond the grace delay
    'failed'         -- a client reported that the media connection failed
);

-- ---------- timestamps ----------
-- Unnamed CHECK constraints from 001 reference the old column names; drop
-- them by catalog lookup instead of relying on generated names.
DO $$
DECLARE
    constraint_name text;
BEGIN
    FOR constraint_name IN
        SELECT conname FROM pg_constraint
        WHERE conrelid = 'calls'::regclass AND contype = 'c'
    LOOP
        EXECUTE format('ALTER TABLE calls DROP CONSTRAINT %I', constraint_name);
    END LOOP;
END
$$;

ALTER TABLE calls RENAME COLUMN started_at TO answered_at;
ALTER TABLE calls RENAME COLUMN created_at TO started_at;
ALTER TABLE calls ALTER COLUMN status SET DEFAULT 'ringing';
ALTER TABLE calls ADD COLUMN end_reason call_end_reason;

ALTER INDEX calls_caller_created_idx RENAME TO calls_caller_started_idx;
ALTER INDEX calls_callee_created_idx RENAME TO calls_callee_started_idx;

-- ---------- legacy rows ----------
-- No backend code wrote calls before this migration, but normalize any
-- manually inserted row so the new constraints can be validated.
UPDATE calls
SET status = 'missed'
WHERE status = 'ringing';
UPDATE calls
SET status = 'ended'
WHERE status = 'active';
UPDATE calls
SET answered_at = NULL
WHERE status IN ('declined', 'missed');
UPDATE calls
SET ended_at = GREATEST(COALESCE(ended_at, now()), COALESCE(answered_at, started_at))
WHERE ended_at IS NULL OR ended_at < COALESCE(answered_at, started_at);
UPDATE calls
SET end_reason = CASE status
    WHEN 'declined' THEN 'declined'::call_end_reason
    WHEN 'missed'   THEN 'timeout'::call_end_reason
    ELSE                 'hangup'::call_end_reason
END;

-- ---------- constraints ----------
ALTER TABLE calls
    ADD CONSTRAINT calls_distinct_participants_check
    CHECK (caller_id IS DISTINCT FROM callee_id OR caller_id IS NULL),
    ADD CONSTRAINT calls_answered_after_start_check
    CHECK (answered_at IS NULL OR answered_at >= started_at),
    ADD CONSTRAINT calls_ended_after_start_check
    CHECK (ended_at IS NULL OR ended_at >= COALESCE(answered_at, started_at)),
    ADD CONSTRAINT calls_status_consistency_check CHECK (
        (status = 'ringing'
            AND answered_at IS NULL AND ended_at IS NULL AND end_reason IS NULL)
     OR (status = 'active'
            AND answered_at IS NOT NULL AND ended_at IS NULL AND end_reason IS NULL)
     OR (status = 'declined'
            AND answered_at IS NULL AND ended_at IS NOT NULL AND end_reason = 'declined')
     OR (status = 'missed'
            AND answered_at IS NULL AND ended_at IS NOT NULL AND end_reason = 'timeout')
     OR (status = 'ended'
            AND ended_at IS NOT NULL
            AND end_reason IN ('hangup', 'disconnected', 'failed'))
    );

-- ---------- indexes ----------
-- At most one ringing or active call per conversation.
CREATE UNIQUE INDEX calls_conversation_live_uq
    ON calls (conversation_id)
    WHERE status IN ('ringing', 'active');
-- Conversation call history, newest first, with (started_at, id) cursors.
CREATE INDEX calls_conversation_started_idx
    ON calls (conversation_id, started_at DESC, id DESC);
-- Expiry sweeper and per-user busy checks only scan live calls.
CREATE INDEX calls_live_started_idx
    ON calls (status, started_at)
    WHERE status IN ('ringing', 'active');

COMMIT;
