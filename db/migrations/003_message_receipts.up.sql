-- =========================================================
-- ChatISEN: migration 003 (up) - persist delivery/read receipts for Issue #12
-- =========================================================
BEGIN;

-- Keep per-participant delivery progress alongside the existing read marker.
ALTER TABLE conversation_participants
    ADD COLUMN last_delivered_at timestamptz,
    ADD COLUMN last_delivered_message_id uuid;

-- A delivery marker must refer to a message in the participant's conversation.
ALTER TABLE conversation_participants
    ADD CONSTRAINT conversation_participants_delivery_message_fkey
    FOREIGN KEY (conversation_id, last_delivered_message_id)
    REFERENCES messages (conversation_id, id)
    ON DELETE SET NULL (last_delivered_message_id);

COMMIT;
