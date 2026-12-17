Test fixtures for FeatureReturnsTests (docs/thuis/README.md, "Tests"). Recorded server responses go here as
`<operation_id>.<case>.json`, copied from a local server run, never hand-written.

Until a server of the returns-simple backend commit (migration 4005) records them again, the `returns_*`
files and `reasons.txt` are hand-written to that contract (backend/docs/contracts/returns.md); re-record
them as dev-loop.md describes and run `scripts/openapi/reasons.mjs --write`, then drop this paragraph.
