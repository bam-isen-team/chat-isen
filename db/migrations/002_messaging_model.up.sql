-- =========================================================
-- ChatISEN: migration 002 (up) - align messaging model with Issue #11
-- =========================================================
BEGIN;

-- Group names are optional; private conversations remain unnamed.
ALTER TABLE conversations DROP CONSTRAINT conversations_check;
ALTER TABLE conversations
    ADD CONSTRAINT conversations_kind_name_check CHECK (
        (kind = 'group' AND direct_pair_key IS NULL)
        OR (kind = 'private' AND name IS NULL AND direct_pair_key IS NOT NULL)
    );
ALTER TABLE conversations
    ADD COLUMN updated_at timestamptz NOT NULL DEFAULT now();
UPDATE conversations SET updated_at = created_at;

-- Use the domain term from the issue and retain the existing read-message
-- marker while adding the requested timestamp-based receipt.
ALTER TABLE memberships RENAME TO conversation_participants;
ALTER INDEX memberships_user_id_idx RENAME TO conversation_participants_user_id_idx;
ALTER TABLE conversation_participants
    RENAME CONSTRAINT memberships_pkey TO conversation_participants_pkey;
ALTER TABLE conversation_participants
    RENAME CONSTRAINT memberships_conversation_id_fkey
    TO conversation_participants_conversation_id_fkey;
ALTER TABLE conversation_participants
    RENAME CONSTRAINT memberships_user_id_fkey TO conversation_participants_user_id_fkey;
ALTER TABLE conversation_participants
    ADD COLUMN last_read_at timestamptz;

-- Standardize message timestamps and keep deterministic cursor pagination.
ALTER TABLE messages RENAME COLUMN sent_at TO created_at;
ALTER TABLE messages RENAME COLUMN edited_at TO updated_at;
ALTER INDEX messages_conversation_sent_at_idx
    RENAME TO messages_conversation_created_at_idx;
ALTER TABLE messages
    ALTER COLUMN updated_at SET DEFAULT now();
UPDATE messages SET updated_at = created_at WHERE updated_at IS NULL;
ALTER TABLE messages
    ALTER COLUMN updated_at SET NOT NULL;

-- A read marker must belong to the same conversation as its participant.
CREATE UNIQUE INDEX messages_conversation_id_id_uq
    ON messages (conversation_id, id);
ALTER TABLE conversation_participants
    DROP CONSTRAINT memberships_last_read_message_id_fkey;
ALTER TABLE conversation_participants
    ADD CONSTRAINT conversation_participants_read_message_fkey
    FOREIGN KEY (conversation_id, last_read_message_id)
    REFERENCES messages (conversation_id, id)
    ON DELETE SET NULL (last_read_message_id);

COMMIT;
