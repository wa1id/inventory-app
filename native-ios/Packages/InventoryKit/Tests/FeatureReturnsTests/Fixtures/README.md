Test fixtures for FeatureReturnsTests (docs/thuis/README.md, "Tests"). Recorded server responses go here as
`<operation_id>.<case>.json`, copied from a local server run, never hand-written.

Recorded as Dev Returns (Partner preset, editor in House) from a server of the returns-simple backend
(migration 4005) on a database seeded with `backend/scripts/dev-seed.sh`. Dev Returns cannot see Walid's own
space, so the seed's two returns there were made the same way in Dev Returns' own space before the lists and
summaries were taken: the lists hold the seed's House return and those two. `state.json` names the ids;
`reasons.txt` comes from `scripts/openapi/reasons.mjs --write`.
