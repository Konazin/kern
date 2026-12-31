ALTER TABLE reservations ADD COLUMN idempotency_key VARCHAR(100);

CREATE INDEX reservations_idempotency_key_idx ON reservations (idempotency_key);
