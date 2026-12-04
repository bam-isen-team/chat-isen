BEGIN;

DROP INDEX messages_client_message_id_uq;
ALTER TABLE messages
    DROP COLUMN client_message_id;

COMMIT;
