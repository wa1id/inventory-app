Test fixtures for AppCoreTests (docs/thuis/README.md, "Tests"). Recorded server responses go here as
`<operation_id>.<case>.json`, copied from a local server run, never hand-written.

`me_get.with_account_url.json` is the one answer the shared dev server cannot give (it signs in
without Pocket ID, so its `account_url` is `null`, as in `me_get.without_account_url.json`): it was
recorded from the same server build (backend `173828c`) run once against a throwaway database with
`THUIS_OIDC_ISSUER=http://localhost:18181` and the client settings, then the database was dropped.
