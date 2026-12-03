ALTER TABLE account ADD COLUMN email_verified_at TIMESTAMP NULL DEFAULT NULL;
ALTER TABLE account ADD COLUMN source VARCHAR(16) NOT NULL DEFAULT 'invite';
UPDATE account SET email_verified_at = created;

CREATE TABLE signup_request (
    id BIGINT UNSIGNED NOT NULL AUTO_INCREMENT PRIMARY KEY,
    email VARCHAR(255) NOT NULL,
    token_hash CHAR(64) NOT NULL,
    created TIMESTAMP NOT NULL,
    expires TIMESTAMP NOT NULL,
    used_at TIMESTAMP NULL DEFAULT NULL,
    UNIQUE KEY ux_signup_request_token (token_hash),
    KEY ix_signup_request_email (email)
);
