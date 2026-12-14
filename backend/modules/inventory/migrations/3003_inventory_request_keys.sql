-- Inventory module (3000-3999), part 4: Idempotency-Key on item and photo
-- creates (POST /items, POST /items/{id}/photos). See
-- docs/contracts/inventory.md, "Idempotency-Key".
--
-- One row per person and key: what was asked (the operation and a SHA-256
-- of the request) and what was answered (the made row's id, the status,
-- the ETag's version and the exact response body), so sending the same
-- request again answers the same, byte for byte, and makes nothing new.
--
-- The row is written in the transaction that makes the item or photo:
-- first claimed (INSERT .. ON CONFLICT DO NOTHING on request_keys_per_person,
-- so a second request with the key waits for the first and then answers
-- from it), then completed with the answer. A request that fails before
-- (an upload that never arrived, a refusal) leaves nothing, and the same
-- key may be sent again.
--
-- Bookkeeping, not inventory: not synced (no sync_xid), never soft-deleted
-- (no deleted_at, so system.purge leaves it alone), never updated after its
-- transaction. Keys count for 30 days (the queries ignore older rows); the
-- inventory.prune_request_keys job deletes them after that. The row is in
-- the space of what was made: a person who can no longer see that space
-- cannot read it.
--
-- The unique index is per person (created_by), not per space: a key means
-- one request of one person wherever it went, and it can only tell people
-- about their own keys (as printing.print_jobs' print_jobs_idempotency).

CREATE TABLE inventory.request_keys (
    id               uuid PRIMARY KEY DEFAULT uuidv7(),
    space_id         uuid NOT NULL REFERENCES core.spaces (id) ON DELETE CASCADE,
    idempotency_key  text NOT NULL CHECK (idempotency_key ~ '^[!-~]{1,200}$'),
    operation        text NOT NULL CHECK (operation IN ('item_create', 'photo_create')),
    request_sha256   bytea NOT NULL CHECK (octet_length(request_sha256) = 32),
    entity_id        uuid,
    response_status  smallint CHECK (response_status BETWEEN 200 AND 299),
    response_version integer,
    response_body    text,
    created_by       uuid NOT NULL DEFAULT core.current_user_id() REFERENCES core.users (id),
    created_at       timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT request_keys_per_person UNIQUE (created_by, idempotency_key),
    -- Claimed (nothing answered yet) or complete, never half.
    CONSTRAINT request_keys_answer CHECK (
        (entity_id IS NULL) = (response_status IS NULL)
        AND (entity_id IS NULL) = (response_version IS NULL)
        AND (entity_id IS NULL) = (response_body IS NULL)
    ),
    UNIQUE (space_id, id)
);
CREATE INDEX request_keys_age ON inventory.request_keys (created_at);
COMMENT ON TABLE inventory.request_keys IS
    'Idempotency-Key of item and photo creates: the request''s hash and the first answer, per person and key, for 30 days.';

CREATE TRIGGER request_keys_created_by BEFORE INSERT OR UPDATE ON inventory.request_keys
    FOR EACH ROW EXECUTE FUNCTION core.stamp_created_by();

ALTER TABLE inventory.request_keys ENABLE ROW LEVEL SECURITY;
ALTER TABLE inventory.request_keys FORCE ROW LEVEL SECURITY;
CREATE POLICY by_space_read ON inventory.request_keys FOR SELECT
    USING (core.can_access(space_id, false));
CREATE POLICY by_space_write ON inventory.request_keys FOR ALL
    USING (core.can_access(space_id, true))
    WITH CHECK (core.can_access(space_id, true));
GRANT SELECT, INSERT, UPDATE, DELETE ON inventory.request_keys TO thuis_app;
