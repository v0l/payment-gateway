ALTER TABLE refund ADD COLUMN idempotency_key VARCHAR(128) NULL;
ALTER TABLE refund ADD COLUMN request_hash CHAR(64) NULL;
ALTER TABLE refund ADD UNIQUE KEY ux_refund_idempotency (payment_id, idempotency_key);
