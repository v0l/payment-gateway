ALTER TABLE webhook_endpoint
    ADD COLUMN previous_secret VARBINARY(256) NULL,
    ADD COLUMN previous_secret_expires TIMESTAMP NULL DEFAULT NULL;
