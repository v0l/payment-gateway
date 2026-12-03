CREATE TABLE terms_acceptance (
    id BIGINT UNSIGNED NOT NULL AUTO_INCREMENT PRIMARY KEY,
    account_id BIGINT UNSIGNED NOT NULL,
    version VARCHAR(64) NOT NULL,
    accepted_at TIMESTAMP(6) NOT NULL,
    ip VARCHAR(64) NULL,
    user_agent VARCHAR(255) NULL,
    INDEX terms_acceptance_account (account_id, id)
);
