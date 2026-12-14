-- Returns module (4000-4999), part 5: drop-off days people chose before
-- migration 4001.
--
-- 4001 added returns.cases.drop_off_by_set with DEFAULT false, so every
-- drop-off day stored before it counted as derived from the shop: the next
-- change of the shop, of the request day or of the shop's drop_off_days
-- replaced it (or, for a shop without drop_off_days, erased it). Before
-- 4001 the server only ever derived a day as requested_on + the shop's
-- drop_off_days when the case was made, so a stored day that differs from
-- that is one a person chose: mark it so.
--
-- A day equal to the derived one stays derived (it would be the same day
-- either way), and so does no day at all (a cleared day goes back to the
-- shop's since 4001). A day derived when the case was made whose request
-- day or shop days changed afterwards can't be told apart from a chosen
-- one; it counts as chosen too, so it stays the day it already was and
-- nothing a person typed is lost.
--
-- Migrations run as thuis_owner, which FORCE row-level security binds like
-- everyone else. Two policies let it see these rows and change them for
-- this one statement; they are dropped again in the same transaction.

CREATE POLICY returns_4004_backfill ON returns.cases FOR ALL TO thuis_owner
    USING (true) WITH CHECK (true);
CREATE POLICY returns_4004_backfill ON returns.shops FOR SELECT TO thuis_owner
    USING (true);

UPDATE returns.cases c SET drop_off_by_set = true
 WHERE NOT c.drop_off_by_set
   AND c.drop_off_by IS NOT NULL
   AND c.drop_off_by IS DISTINCT FROM
       c.requested_on + (SELECT s.drop_off_days FROM returns.shops s
                          WHERE s.space_id = c.space_id AND s.id = c.shop_id);

DROP POLICY returns_4004_backfill ON returns.shops;
DROP POLICY returns_4004_backfill ON returns.cases;
