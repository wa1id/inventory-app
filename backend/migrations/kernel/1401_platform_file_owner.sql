-- Platform area (1400-1499), part 2: which module a file belongs to.
--
-- A return label, its rendered picture, a drop-off receipt and an item photo
-- are ordinary core.files rows. Space access alone used to decide who could
-- list, download, rename or delete them through /api/v1/files, so a member
-- without returns.read could read a return label (names, home address,
-- tracking number) in a space they share. owner_kind names the record kind
-- the file belongs to; thuis_kernel::files then asks for that kind's
-- read_permission to see the file and its write_permission to rename or
-- delete it (core.entity_kinds). NULL: a plain upload, space access only.
--
-- Set by the module that stores the file (files::create with an owner) or
-- adopts an upload (files::adopt, a receipt linked to a return). It never
-- changes once set: otherwise anyone who may write in the space could take
-- a label out from under returns.read by clearing it.

ALTER TABLE core.files ADD COLUMN owner_kind text REFERENCES core.entity_kinds (kind);
COMMENT ON COLUMN core.files.owner_kind IS
    'The record kind the file belongs to (returns.case, inventory.item); its permissions guard the file. Set once.';

CREATE FUNCTION core.files_keep_owner() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
    IF OLD.owner_kind IS NOT NULL AND NEW.owner_kind IS DISTINCT FROM OLD.owner_kind THEN
        RAISE EXCEPTION 'a file''s owner never changes'
            USING ERRCODE = '23514', CONSTRAINT = 'files_owner_kind_fixed';
    END IF;
    RETURN NEW;
END;
$$;
COMMENT ON FUNCTION core.files_keep_owner() IS
    'BEFORE UPDATE on core.files: owner_kind is set once (NULL to a kind) and never changes after.';
CREATE TRIGGER files_keep_owner BEFORE UPDATE ON core.files
    FOR EACH ROW EXECUTE FUNCTION core.files_keep_owner();

CREATE INDEX files_by_owner_kind ON core.files (owner_kind) WHERE owner_kind IS NOT NULL;
