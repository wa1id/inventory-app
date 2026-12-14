Test fixtures for FeatureInventoryTests (docs/thuis/README.md, "Tests").

- `<operation_id>.<case>.json`: server responses recorded from a local Thuis server (dev seed, person
  "Dev Inventory", December 2026), never hand-written. The full sync was pulled with `limit=5`, so it
  comes in four pages (`full.p1` to `full.p4`); `incremental` follows it after a rename, a delete and
  a move of Scissors from House to the personal space. Tests edit decoded copies for the cases a
  server cannot be made to send on demand (a `reset`, `dropped_space_ids` on a middle page,
  departures).
- `reasons.txt`: made by `scripts/openapi/reasons.mjs` from the backend sources.
- `legacy-v5.db`: build 18's parity fixture at `user_version` 5 (from InventoryStorageTests).
- `legacy-v7.db`: the backend's household fixture at `user_version` 7
  (`backend/modules/inventory/tests/fixtures/household-v7.db`).
