-- =========================================================
-- ChatISEN: migration 003 (down) - remove persisted delivery receipts
-- =========================================================
BEGIN;

ALTER TABLE conversation_participants
    DROP CONSTRAINT conversation_participants_delivery_message_fkey;
ALTER TABLE conversation_participants
    DROP COLUMN last_delivered_message_id,
    DROP COLUMN last_delivered_at;

COMMIT;
