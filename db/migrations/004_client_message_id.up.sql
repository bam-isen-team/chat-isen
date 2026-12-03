BEGIN;

ALTER TABLE messages
    ADD COLUMN client_message_id uuid;

CREATE UNIQUE INDEX messages_client_message_id_uq
    ON messages (conversation_id, sender_id, client_message_id)
    WHERE client_message_id IS NOT NULL;

COMMIT;
