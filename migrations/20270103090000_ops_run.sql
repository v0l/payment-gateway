CREATE TABLE ops_run (
    id BIGINT UNSIGNED NOT NULL AUTO_INCREMENT PRIMARY KEY,
    kind VARCHAR(16) NOT NULL,
    status VARCHAR(8) NOT NULL,
    started TIMESTAMP(6) NOT NULL,
    finished TIMESTAMP(6) NOT NULL,
    size_bytes BIGINT UNSIGNED NULL,
    detail VARCHAR(255) NULL,
    INDEX ops_run_kind_status (kind, status, finished)
);
