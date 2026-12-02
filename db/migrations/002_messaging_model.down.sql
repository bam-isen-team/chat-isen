-- =========================================================
-- ChatISEN: migration 002 (down) - revert Issue #11 schema alignment
-- =========================================================
BEGIN;

-- Restore the original message timestamp names. Rows not previously edited
-- are represented by updated_at = created_at and revert to edited_at = NULL.
UPDATE messages SET updated_at = NULL WHERE updated_at = created_at;
ALTER TABLE messages ALTER COLUMN updated_at DROP DEFAULT;
ALTER TABLE messages ALTER COLUMN updated_at DROP NOT NULL;
ALTER TABLE messages RENAME COLUMN updated_at TO edited_at;
ALTER TABLE messages RENAME COLUMN created_at TO sent_at;
ALTER INDEX messages_conversation_created_at_idx
    RENAME TO messages_conversation_sent_at_idx;

ALTER TABLE conversation_participants
    DROP CONSTRAINT conversation_participants_read_message_fkey;
ALTER TABLE conversation_participants
    ADD CONSTRAINT memberships_last_read_message_id_fkey
    FOREIGN KEY (last_read_message_id) REFERENCES messages (id) ON DELETE SET NULL;
DROP INDEX messages_conversation_id_id_uq;

ALTER TABLE conversation_participants DROP COLUMN last_read_at;
ALTER TABLE conversation_participants RENAME TO memberships;
ALTER INDEX conversation_participants_user_id_idx RENAME TO memberships_user_id_idx;
ALTER TABLE memberships
    RENAME CONSTRAINT conversation_participants_pkey TO memberships_pkey;
ALTER TABLE memberships
    RENAME CONSTRAINT conversation_participants_conversation_id_fkey
    TO memberships_conversation_id_fkey;
ALTER TABLE memberships
    RENAME CONSTRAINT conversation_participants_user_id_fkey TO memberships_user_id_fkey;

ALTER TABLE conversations DROP COLUMN updated_at;
ALTER TABLE conversations DROP CONSTRAINT conversations_kind_name_check;
ALTER TABLE conversations
    ADD CONSTRAINT conversations_check CHECK (
        (kind = 'group' AND name IS NOT NULL AND direct_pair_key IS NULL)
        OR (kind = 'private' AND name IS NULL AND direct_pair_key IS NOT NULL)
    );

COMMIT;
