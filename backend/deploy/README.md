# Running Thuis on the NAS

This is the runbook for the TrueNAS app **thuis-app**: setting it up once,
upgrading it, and getting your data back when something goes wrong.

Steps marked **[you, NAS]**, **[you, Cloudflare]** or **[you, GitHub]** are
yours to run or approve. Nothing here was run on the NAS or in Cloudflare
for you. Everything else (building, testing) runs on this computer or in
GitHub Actions.

## What runs where

One TrueNAS custom app, `thuis-app`, with these containers:

| Container | What it does | Memory limit |
|---|---|---|
| `thuis-db` | PostgreSQL 18: the Thuis database and Pocket ID's | 1 GB |
| `thuis-predump` | Runs once at every start: a backup of both databases before anything changes | 512 MB |
| `thuis-migrate` | Runs once after that: updates the database structure for the new version | 256 MB |
| `thuis-api` | The Thuis server (app, console, API); it also renders return-label PDFs in short-lived child processes (`thuis render-worker`, at most 2 at once, each limited to 512 MB of address space and 20 seconds, first to go if memory runs out) | 512 MB |
| `pocket-id` | Sign-in with passkeys (auth.wystudio.be) | 256 MB |
| `thuis-backup` | Backups on a schedule: dumps, the off-site copy to R2, checks and the weekly restore test | 768 MB |

Nothing listens on the LAN or the internet. Cloudflare's tunnel reaches
`thuis-api` and `pocket-id` through the cloudflared app's Docker network.
The database is on a private network with no way out.

Where the data lives:

| Dataset | Mounted as | Holds | Settings |
|---|---|---|---|
| `apps/appdata/thuis-app/postgres` | `thuis-db` | the live database | recordsize=16K, lz4, atime=off |
| `apps/appdata/thuis-app/config` | several | `compose.yaml`, `thuis.env`, the database init scripts, Pocket ID uploads, `secrets/` | default |
| `tank/private/thuis-app/files` | `thuis-api` | photos, label PDFs, rendered labels | recordsize=1M, lz4 |
| `tank/private/thuis-app/backups` | `thuis-backup` | database dumps | recordsize=1M, lz4 |

The backup schedule (times are Brussels time):

| What | When | Kept |
|---|---|---|
| ZFS snapshot of `apps/appdata/thuis-app` | every hour (TrueNAS task) | 48 hours |
| ZFS snapshot of `tank/private` | daily (exists) | 30 days |
| Database dump of `thuis` and `pocketid` | 00:05, 06:05, 12:05, 18:05 | everything from the last 48 hours, the newest of each of the last 30 days, the newest of each of the last 12 months |
| Dump before every update | at every start of the app | 30 days, at least the newest 3 |
| Off-site copy to R2 (dumps, files, config without secrets) | 03:15 nightly | 7 daily, 4 weekly, 12 monthly |
| Off-site check (reads back 5% of the data) | Saturdays 05:15 | result only |
| Restore test (newest off-site dump into a throwaway database, then `thuis verify`) | Sundays 05:15 | result only |

Only Thuis's own folders are mounted into `thuis-backup`, so nothing else
from the NAS can go off-site. The `secrets` folder is hidden from it too.

## One-time setup

### 1. Datasets **[you, NAS]**

On the NAS shell (`ssh nas`), create the datasets with the TrueNAS
middleware, so they show up in the UI like any other:

```sh
sudo midclt call pool.dataset.create '{"name": "apps/appdata/thuis-app", "type": "FILESYSTEM"}'
sudo midclt call pool.dataset.create '{"name": "apps/appdata/thuis-app/postgres", "type": "FILESYSTEM", "recordsize": "16K", "compression": "LZ4", "atime": "OFF"}'
sudo midclt call pool.dataset.create '{"name": "apps/appdata/thuis-app/config", "type": "FILESYSTEM"}'
sudo midclt call pool.dataset.create '{"name": "tank/private/thuis-app", "type": "FILESYSTEM"}'
sudo midclt call pool.dataset.create '{"name": "tank/private/thuis-app/files", "type": "FILESYSTEM", "recordsize": "1M", "compression": "LZ4"}'
sudo midclt call pool.dataset.create '{"name": "tank/private/thuis-app/backups", "type": "FILESYSTEM", "recordsize": "1M", "compression": "LZ4"}'
```

(The same with plain ZFS, if you prefer:
`sudo zfs create -o recordsize=16K -o compression=lz4 -o atime=off apps/appdata/thuis-app/postgres`, and so on.)

Every container runs as the TrueNAS apps user (568), so give it the folders:

```sh
sudo chown -R 568:568 /mnt/apps/appdata/thuis-app /mnt/tank/private/thuis-app
sudo chmod 0750 /mnt/apps/appdata/thuis-app/postgres /mnt/tank/private/thuis-app/backups
```

Check the settings:

```sh
zfs get -o name,property,value recordsize,compression,atime \
  apps/appdata/thuis-app/postgres tank/private/thuis-app/files tank/private/thuis-app/backups
```

Check that the existing daily snapshot task of `tank/private` is recursive
(Data Protection > Periodic Snapshot Tasks), so it covers the new datasets.

### 2. Hourly snapshots **[you, NAS]**

A snapshot every hour of the database and config, kept 48 hours. In the UI:
Data Protection > Periodic Snapshot Tasks > Add: dataset
`apps/appdata/thuis-app`, recursive, keep 48 hours, schedule hourly. Or:

```sh
sudo midclt call pool.snapshottask.create '{
  "dataset": "apps/appdata/thuis-app", "recursive": true,
  "lifetime_value": 48, "lifetime_unit": "HOUR",
  "naming_schema": "hourly-%Y-%m-%d_%H-%M", "allow_empty": false,
  "schedule": {"minute": "0", "hour": "*", "dom": "*", "month": "*", "dow": "*"}
}'
```

A snapshot of a running database is safe to go back to: PostgreSQL treats it
like a power cut and recovers.

### 3. Files on the config dataset **[you, NAS]**

From this computer, copy the deploy files to the NAS:

```sh
scp backend/deploy/truenas/{compose.yaml,.env.example,make-secrets.sh} \
    backend/deploy/postgres/initdb/* nas:/tmp/
```

Then on the NAS:

```sh
C=/mnt/apps/appdata/thuis-app/config
sudo install -o 568 -g 568 -m 0644 /tmp/compose.yaml $C/compose.yaml
sudo install -o 568 -g 568 -m 0644 /tmp/.env.example $C/thuis.env
sudo install -d -o 568 -g 568 -m 0755 $C/postgres-initdb $C/pocket-id
sudo install -o 568 -g 568 -m 0644 /tmp/01-roles.sql $C/postgres-initdb/
sudo install -o 568 -g 568 -m 0755 /tmp/02-database.sh /tmp/03-service-roles.sh $C/postgres-initdb/
```

Edit `$C/thuis.env` (`sudo nano $C/thuis.env`): the R2 address (step 7), and
the two image lines (step 9). Everything else has the right default.

### 4. Secrets **[you, NAS]**

```sh
sudo bash /tmp/make-secrets.sh /mnt/apps/appdata/thuis-app/config
```

This creates `config/secrets/` (only the apps user can read it) with random
passwords for every database role, the restic password, the Thuis master key
and the Pocket ID key, plus the three database connection URLs made from
those passwords (`thuis_database_url`, `thuis_migration_database_url`,
`pocket_id_database_url`). The containers get the URLs as Docker secrets
(files under `/run/secrets`), never as environment variables, so they do not
show in `docker inspect`. It prints no secret and never overwrites one; it
gives every file in the folder to 568:568, mode 0600.

**Now copy these four into your password manager and onto the printed
recovery sheet.** They are never backed up, and without them the off-site
copy cannot be read and encrypted settings are lost:

```sh
S=/mnt/apps/appdata/thuis-app/config/secrets
sudo cat $S/restic_password; echo
sudo cat $S/master_key
sudo cat $S/pocket_id_encryption_key; echo
sudo cat $S/postgres_password; echo
clear
```

Two files stay empty for now: `r2.env` (step 7) and `backup_agent_token`
(step 10). So do `oidc_client_secret`, `pocket_id_api_key`, `apns_key.p8`
(step 12) and `anthropic_api_key` (step 13) until you set those up.

### 5. Access to the images **[you, GitHub + NAS]**

GitHub Actions publishes the images to GHCR as private packages. Either make
the two packages public (GitHub > your profile > Packages > thuis and
thuis-backup > Package settings > Change visibility), or let the NAS sign in:
create a GitHub token with only `read:packages`, and add it in TrueNAS under
Apps > Configuration > Manage Container Image Registries (registry
`ghcr.io`, your GitHub user name, the token).

### 6. Cloudflare tunnel **[you, Cloudflare]**

In Zero Trust > Networks > Tunnels, open the tunnel the cloudflared app uses,
then Public hostnames > Add:

| Hostname | Service |
|---|---|
| `thuis.wystudio.be` | `HTTP` `thuis-api:8080` |
| `auth.wystudio.be` | `HTTP` `pocket-id:1411` |

Then:

* **Access on the console only.** Zero Trust > Access > Applications > Add
  > Self-hosted: domain `thuis.wystudio.be`, path `admin`, with a policy that
  allows only your own email. Leave the rest of the hostname without Access:
  the iPhone app cannot do the Access login.
* **No Cloudflare rate limit** (decided): the free plan allows one rule and
  it is not used. The server limits sign-ins itself; set
  `THUIS_TRUSTED_PROXIES` in `thuis.env` to the tunnel network's subnets
  (`sudo docker network inspect ix-cloudflared_default`) so only cloudflared
  can name the client's address.

After a cloudflared app update, check that its network is still called
`ix-cloudflared_default` (`sudo docker network ls | grep cloudflared`). If it
changed, set `THUIS_TUNNEL_NETWORK` in `thuis.env`.

### 7. R2 bucket and its token **[you, Cloudflare + NAS]**

1. R2 > Create bucket: `thuis-backups`, location automatic. This bucket is
   only for Thuis.
2. R2 > Manage API tokens > Create API token: permission **Object Read &
   Write**, **Apply to specific buckets only: `thuis-backups`**, no expiry.
   Copy the Access Key ID and the Secret Access Key.
3. On the NAS, put them in `r2.env` without echoing them:

   ```sh
   S=/mnt/apps/appdata/thuis-app/config/secrets
   read -rp 'Access Key ID: ' id; read -rsp 'Secret Access Key: ' key; echo
   printf 'AWS_ACCESS_KEY_ID=%s\nAWS_SECRET_ACCESS_KEY=%s\n' "$id" "$key" | sudo tee $S/r2.env >/dev/null
   unset id key
   ```

   Save both in your password manager too.
4. In `thuis.env`, set `RESTIC_REPOSITORY=s3:https://<account id>.r2.cloudflarestorage.com/thuis-backups`
   (the account id is on the R2 overview page).

### 8. Install the app **[you, NAS]**

Apps > Discover Apps > ⋮ > Install via YAML. Name: `thuis-app`. Paste
`backend/deploy/truenas/truenas-app.yaml`:

```yaml
include:
  - path: /mnt/apps/appdata/thuis-app/config/compose.yaml
    env_file:
      - /mnt/apps/appdata/thuis-app/config/thuis.env
services: {}
```

(The real compose file stays on the config dataset, so it is snapshotted
and backed up; the app in TrueNAS only points at it.)

### 9. First start **[you, NAS]**

Put the image lines from the newest GitHub Actions run of the `backend`
workflow (its summary shows them) into `thuis.env`, then Save/Start the app.
What happens:

1. `thuis-db` starts and, the very first time, creates the roles and the
   `thuis` and `pocketid` databases from `postgres-initdb/`.
2. `thuis-predump` makes a dump (and keeps its report until the API is up).
3. `thuis-migrate` creates the tables.
4. `thuis-api` and `pocket-id` start; `thuis-backup` starts its schedule.

Check: all containers are running or "Exited (0)" for the two one-shots, and
`https://thuis.wystudio.be/readyz` says `"ready"`. Logs:
`sudo docker logs ix-thuis-app-thuis-migrate-1` (and so on).

Then the first person, you, as household admin:

```sh
sudo docker exec ix-thuis-app-thuis-api-1 thuis admin create-user --name "<your name>" --admin --locale nl
```

### 10. Agent tokens **[you, NAS]**

Each agent gets its own token, which can only do its one job.

The backup container, so its reports reach the System page:

```sh
sudo docker exec ix-thuis-app-thuis-api-1 \
  thuis admin agent-token --name thuis-backup --scope system.backup_report
```

It shows the token once. Put it in the secrets folder and restart the backup
container:

```sh
S=/mnt/apps/appdata/thuis-app/config/secrets
read -rsp 'Token: ' t; echo; printf '%s' "$t" | sudo tee $S/backup_agent_token >/dev/null; unset t
sudo docker restart ix-thuis-app-thuis-backup-1
```

The print agent on this computer, the same way with
`--name zebra --scope printing.agent`; its token goes into the print agent's
settings on this computer (see the printing area's instructions).

### 11. Off-site backups, first run **[you, NAS]**

```sh
B="sudo docker exec ix-thuis-app-thuis-backup-1 thuis-backup"
$B init-repo       # once: creates the encrypted repository in R2
$B dump
$B offsite
$B restore-test    # proves the copy in R2 can be restored
$B list
```

When `restore-test` says ok, Phase 0's "a restic backup to R2 has been
restored once" is done.

### 12. Pocket ID **[you, browser]**

1. Open `https://auth.wystudio.be/signup/setup` (Pocket ID 3; plain
   `/setup` is the sign-in page) and create your admin account with a
   passkey. A synced passkey (iCloud Keychain, Proton Pass) works on the
   computer and the iPhone alike. On "Which features do you want to
   enable?", turn on **API keys** only (step 5 needs it); everything else
   stays off. Locked out later? On the NAS,
   `sudo docker exec ix-thuis-app-pocket-id-1 /app/pocket-id one-time-access-token <username>`
   prints a one-time sign-in link, from which you add a new passkey.
2. Administration > Clients > Add client:
   * Name: `Thuis`; client type **Confidential** (the Thuis server keeps
     the secret).
   * Callback URL: `https://thuis.wystudio.be/auth/callback` (one callback
     for the web console and the iPhone app; the app gets a one-time code
     from it and swaps it with PKCE).
   * Create client. The secret is shown once, on the Credentials tab: copy
     it now (step 3).
   * Security: **PKCE on**. Advanced: **Allow device code sign-in off**
     (Thuis does not use it). Save.
   * Access tab: **All users** (a new client starts with "No one can sign
     in"). Who gets into Thuis is decided by Thuis's invites, not here.
3. **[you, NAS]** Put the client id in `config/thuis.env`
   (`THUIS_OIDC_CLIENT_ID=...`) and the client secret in
   `config/secrets/oidc_client_secret` (no newline needed):

   ```sh
   read -rsp 'Client secret: ' t; echo; printf '%s' "$t" | sudo tee $S/oidc_client_secret >/dev/null; unset t
   ```

   compose then sets `THUIS_OIDC_ISSUER` (= `POCKET_ID_APP_URL`),
   `THUIS_OIDC_CLIENT_SECRET_FILE` and `THUIS_OIDC_INTERNAL_URL`
   (`http://pocket-id:1411`, so the server reads Pocket ID's discovery
   document over the internal network). Restart the app.
4. **[you, NAS + browser]** Link your own Thuis account (made in step 9)
   to your Pocket ID account: make an invite for yourself and open it in
   the browser where you are signed in to Pocket ID (or on the iPhone):

   ```sh
   sudo docker exec ix-thuis-app-thuis-api-1 thuis admin invite --user <your user id from step 9>
   ```

   Pocket ID signs you in (with the passkey, or at once if its session is
   still open) and Thuis binds the two accounts. An invite for an existing
   person never makes a Pocket ID account, also with step 5 on; that is
   only for newcomers invited by name.
5. Optional: let invites create the newcomer's Pocket ID account. In Pocket
   ID, My account > Developers > API keys > Create API key (the "API keys"
   feature from step 1 must be on): permissions **Custom**, with Users
   **Write** and Login codes **Allow**, everything else None; pick an
   expiry date and put it in your calendar, because invites stop creating
   accounts when it runs out (Rotate, with no grace period, makes a new
   value). Write it to `config/secrets/pocket_id_api_key` the same way and
   set `THUIS_POCKET_ID_API=on` in `thuis.env`. Without it, you create the
   account in Pocket ID by hand (CONVENTIONS.md, identity notes).
6. Optional, for push notifications on the iPhone: an APNs key (.p8) from
   the Apple developer account into `config/secrets/apns_key.p8`, and
   `THUIS_APNS_KEY_ID`, `THUIS_APNS_TEAM_ID` and `THUIS_APNS_TOPIC` (the
   app's bundle id) in `thuis.env`. Without them notifications are kept in
   the app and not pushed.

### 13. Photo suggestions (optional) **[you, Anthropic Console + NAS]**

The app can suggest a name, category and tags from a photo of an item; the
server asks Claude for them. Without a key this is off: the app lets people
type, and nothing is sent anywhere.

1. In the Anthropic Console (console.anthropic.com), make an API key for
   Thuis only, in a workspace with a monthly spend limit (the server also
   limits each person to 6 photos a minute and 60 an hour, and the
   household to 500 a day).
2. **[you, NAS]** Write it to `config/secrets/anthropic_api_key`:

   ```sh
   read -rsp 'Anthropic API key: ' t; echo; printf '%s' "$t" | sudo tee $S/anthropic_api_key >/dev/null; unset t
   ```

3. Optional: another model in `thuis.env` (`THUIS_RECOGNIZE_MODEL`, default
   `claude-haiku-5-5`). Restart the app. The log line `photo recognition
   is on` names the model; `GET /api/v1/recognize/status` answers
   `available: true`.

The key is not on the recovery sheet: if it is lost, make a new one. To turn
suggestions off, empty the file (`: | sudo tee $S/anthropic_api_key`) and
restart. Photos are sent to Anthropic and not kept by Thuis; neither the
photo nor the answer is logged.

## Upgrading

GitHub Actions builds both images on every push to `main` that touches
`backend/`, after the tests pass, and tags them `sha-<commit>`. Upgrades are
always both images of the same commit. **[you, NAS]**

1. Copy the two lines from the run's summary (they include the digests) into
   `/mnt/apps/appdata/thuis-app/config/thuis.env`:

   ```
   THUIS_IMAGE=ghcr.io/<owner>/thuis:sha-1a2b3c4@sha256:...
   THUIS_BACKUP_IMAGE=ghcr.io/<owner>/thuis-backup:sha-1a2b3c4@sha256:...
   ```

2. Apps > thuis-app > Edit > Save (or Stop, then Start). The app then makes a
   dump (`thuis-predump`), and only when that worked applies the database
   changes (`thuis-migrate`, as the owner role, which the API never gets),
   and only when that worked starts the new `thuis-api`.
3. Check that `thuis-migrate` exited with 0, and `/readyz`.

If the predump fails, nothing else happens: the old database is untouched.
Fix the cause (usually disk space or the database password) and start again.

When a release changes `compose.yaml`, `.env.example` or `make-secrets.sh`,
copy them to the NAS again (step 3) and run `make-secrets.sh` (step 4)
before step 2. The release that moved the database URLs into secret files
needs this: `make-secrets.sh` writes `thuis_database_url`,
`thuis_migration_database_url` and `pocket_id_database_url` and removes the
old `*.env` connection files, and the new `compose.yaml` does not start
without them. The same release renamed the console's session cookie to
`__Host-thuis_session`: everyone signs in to the web console once more.

**Rolling back.** Database changes only go forward, and an older version
refuses a database that a newer one migrated: `thuis-migrate` stops with
"the database is newer than this binary", so the old `thuis-api` does not
start, and `/readyz` lists the versions under `newer_migrations`. So a
rollback is: the previous images **and** the database from just before the
upgrade.

1. Stop the app (Apps > thuis-app > Stop).
2. Find the dump the upgrade made: the `thuis-<time>.dump` that the
   predump of that start wrote to
   `/mnt/tank/private/thuis-app/backups/predump/` (kept 30 days, the newest
   3 always). Pick it by its time (the name is the UTC time it was made),
   not "the newest": every start makes one, so any restart after the
   upgrade made newer ones, of the migrated database.

   ```sh
   ls -l /mnt/tank/private/thuis-app/backups/predump/
   ```

3. Start only the database and restore that dump into it, as in recipe B
   below (`sudo docker start ix-thuis-app-thuis-db-1`, then the `docker cp`
   and `docker exec` lines with `D` set to the predump's path). Pocket ID's
   database was not migrated by Thuis; leave it.
4. Set the previous two image lines in `thuis.env`, and start the app.
   `thuis-migrate` finds nothing to do, and `/readyz` is `ready`.

Whatever was done in the app between the upgrade and the rollback is lost
(it is in the database you replaced). To keep it, take a dump first
(`sudo docker exec ix-thuis-app-thuis-backup-1 thuis-backup dump`) and copy
the rows you need out of it later, as at the end of recipe B.

Postgres itself and Pocket ID are pinned by version and digest in
`compose.yaml`. Update them by changing that file (from the repository),
one at a time, after reading their release notes.

The `thuis` image carries **pdfium `chromium/8179`** (from
[pdfium-binaries](https://github.com/bblanchon/pdfium-binaries), linux x64)
at `/usr/local/lib/libpdfium.so`, for return-label PDFs. Its version and
SHA-256 are pinned in `deploy/docker/Dockerfile` and
`scripts/fetch-pdfium.sh` (the same build the tests use); updating it is a
code change with tests (CONVENTIONS.md, render notes), not a NAS task.
The server renders PDFs in child processes with memory, CPU and time
limits, and a Landlock sandbox (no file or network access) when the kernel
and Docker allow it (Linux 5.13 or newer); nothing to set up.

## Restoring

First decide what you need. Each recipe says how long it takes.

### A. Undo the last hours: a ZFS snapshot (10 minutes) **[you, NAS]**

For a bad update or deleted data within the last 48 hours. Stop the app
(Apps > thuis-app > Stop), then roll the database dataset back to the hourly
snapshot just before the problem:

```sh
zfs list -t snapshot -o name,creation apps/appdata/thuis-app/postgres | tail
sudo zfs rollback -r apps/appdata/thuis-app/postgres@hourly-2026-12-13_14-00
```

`-r` deletes the snapshots taken after that one. To look first without
losing anything, clone it instead (`zfs clone ... apps/appdata/thuis-restore`).
Start the app again.

### B. From a local dump (30 minutes) **[you, NAS]**

Find the dump: `sudo docker exec ix-thuis-app-thuis-backup-1 thuis-backup list`.
Stop the API, Pocket ID and the backup scheduler (it must not dump, or
thin out dumps, halfway through), put the dump into the database container,
and restore it into a fresh database:

```sh
D=/mnt/tank/private/thuis-app/backups/dumps/thuis-20261213T120500Z.dump   # the dump you chose
sudo docker stop ix-thuis-app-thuis-api-1 ix-thuis-app-pocket-id-1 ix-thuis-app-thuis-backup-1
sudo docker cp "$D" ix-thuis-app-thuis-db-1:/tmp/restore.dump
sudo docker exec ix-thuis-app-thuis-db-1 sh -c '
  psql -U postgres -c "DROP DATABASE thuis WITH (FORCE)" &&
  /docker-entrypoint-initdb.d/02-database.sh &&
  /docker-entrypoint-initdb.d/03-service-roles.sh &&
  pg_restore -U postgres --exit-on-error -d thuis /tmp/restore.dump &&
  rm /tmp/restore.dump'
```

The init scripts recreate the empty database with its owner and grants.
For Pocket ID, do the same with the `pocketid-...` dump and database name
(`DROP DATABASE pocketid`, then `03-service-roles.sh`, then
`pg_restore -U postgres --exit-on-error -d pocketid`). Then start the app
again (Stop, Start; that starts the backup scheduler again too): the
predump and migrate run as at every start.

If the dump is only a few minutes old, Pocket ID restarts a few times with
"there's already one instance of Pocket ID running": the dump still names
the instance that was running when it was made. That clears by itself about
two minutes after the dump's time; nothing to do. (`deploy/local/run-local-test.sh`
runs this recipe, for both databases, on every run.)

To get back only a few rows, restore the dump into a second database next to
the live one instead (`createdb -U postgres -O thuis_owner thuis_restore`,
then `pg_restore ... -d thuis_restore`), copy what you need with SQL, and
drop it.

### C. The NAS is gone: from R2 onto another machine (about 2 hours)

You need: a Linux machine with Docker; from your password manager the
restic password, the R2 keys, the master key and the Pocket ID key; and the
repository's address (`s3:https://<account id>.r2.cloudflarestorage.com/thuis-backups`).

1. **Folders and keys (15 min).** On the new machine, make four folders, for
   example under `/srv/thuis`: `config`, `postgres`, `files`, `backups`, all
   owned by 568:568. Write the restic password into
   `/srv/thuis/restic_password` (0600).
2. **Download the newest off-site copy (30 min, depends on size).** With the
   backup image itself:

   ```sh
   sudo docker run --rm --user 0 \
     -e RESTIC_REPOSITORY='s3:https://<account id>.r2.cloudflarestorage.com/thuis-backups' \
     -e AWS_ACCESS_KEY_ID -e AWS_SECRET_ACCESS_KEY -e AWS_DEFAULT_REGION=auto \
     -e RESTIC_PASSWORD_FILE=/pw -e RESTIC_CACHE_DIR=/tmp/cache \
     -v /srv/thuis/restic_password:/pw:ro -v /srv/thuis/restore:/restore \
     --entrypoint restic ghcr.io/<owner>/thuis-backup:<tag> \
     restore latest --host thuis-backup --target /restore
   ```

   (Export `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY` in the shell first
   with `read -rs`.) You get `/srv/thuis/restore/{backups,files,config}`.
3. **Put things in place (15 min).** Copy `restore/config/*` to
   `/srv/thuis/config`, `restore/files/*` to `/srv/thuis/files`, and
   `restore/backups/*` to `/srv/thuis/backups`, then `chown -R 568:568
   /srv/thuis`. In `config/thuis.env`, set the four `THUIS_HOST_*` folders to
   the new paths.
4. **Secrets (10 min).** Recreate `config/secrets/` and, **before** running
   `make-secrets.sh`, write the old `restic_password`, `master_key` (the
   64 hex characters you saved, plus a newline) and
   `pocket_id_encryption_key` into it. Fill in `r2.env`. Then run
   `sudo bash make-secrets.sh /srv/thuis/config`: it keeps those files,
   makes new database passwords and URLs, and gives every file to 568:568
   with mode 0600 (files you wrote with `sudo` are root's until then, and
   the containers could not read them). Check with
   `sudo ls -ln /srv/thuis/config/secrets`.
5. **Database only, then the dumps (20 min).** Create the tunnel network name
   the compose file expects (`docker network create ix-cloudflared_default`,
   or set `THUIS_TUNNEL_NETWORK` to your cloudflared's network), then:

   ```sh
   cd /srv/thuis/config
   sudo docker compose -p thuis-app --env-file thuis.env -f compose.yaml up -d thuis-db
   ```

   Restore the newest `thuis-*.dump` and `pocketid-*.dump` from
   `/srv/thuis/backups/dumps` into it as in recipe B, with two differences:
   the init scripts already made the empty databases, so skip the
   `DROP DATABASE` and the two init scripts; and outside TrueNAS the
   containers are called `thuis-app-<service>-1` (no `ix-` in front), so
   the database container is `thuis-app-thuis-db-1`:

   ```sh
   D=/srv/thuis/backups/dumps/thuis-20261213T120500Z.dump   # the newest
   sudo docker cp "$D" thuis-app-thuis-db-1:/tmp/restore.dump
   sudo docker exec thuis-app-thuis-db-1 sh -c '
     pg_restore -U postgres --exit-on-error -d thuis /tmp/restore.dump &&
     rm /tmp/restore.dump'
   ```

   Then the same for the `pocketid-...` dump with `-d pocketid`.
6. **Everything (10 min).** `sudo docker compose -p thuis-app --env-file
   thuis.env -f compose.yaml up -d`. The predump and migrate run first, then
   the API. Check `/readyz` on the machine
   (`sudo docker exec thuis-app-thuis-api-1 thuis healthcheck`). Every other
   command in this README names TrueNAS's `ix-thuis-app-...` containers;
   on this machine drop the `ix-`.
7. **Point the tunnel at it (15 min) [you, Cloudflare].** Run cloudflared on
   the new machine with the same tunnel (Zero Trust > Tunnels > your tunnel >
   install a connector), on the network from step 5. The public hostnames
   stay the same.
8. **Check (15 min).** Sign in on your phone, open the System page, pair a new
   backup token (step 10 above), and run `thuis-backup dump` and
   `thuis-backup offsite` once.

## What the System page shows

The console's System page (and your phone, when something fails) shows one
line per check, from what `thuis-backup` reports after every run:

| Line | Comes from | Turns red when |
|---|---|---|
| Database backup | the 6-hourly dump | a dump fails, or no dump worked for 7 hours |
| Backup before update | the predump at every start | it fails (the update then did not start) |
| Off-site copy | the nightly restic run | it fails, or none worked for 26 hours |
| Off-site check | Saturday's read-back | it finds a problem |
| Restore test | Sunday's test | the restore or `thuis verify` fails |

Each line shows when it last worked, the size, the dump file or the off-site
snapshot, and the message of the last failure. You get a push for a
failure, once per incident, not every hour. Disk, pool and snapshot-task
problems are TrueNAS's own alerts. If the whole NAS is off, nothing can tell
you: the app shows that it cannot reach the server.

To back up right away: `sudo docker exec ix-thuis-app-thuis-backup-1
thuis-backup dump` (or `offsite`).

## For development

Build both images (from `backend/`; keep cargo to 4 jobs on a shared
machine):

```sh
docker build -f deploy/docker/Dockerfile --build-arg CARGO_BUILD_JOBS=4 -t thuis-ops-test/thuis:local .
docker build -f deploy/backup/Dockerfile --build-arg THUIS_IMAGE=thuis-ops-test/thuis:local \
  -t thuis-ops-test/thuis-backup:local .
```

Run the whole stack locally (ports 18180 and 18181 on 127.0.0.1, temporary
folders, a local restic repository instead of R2, a stand-in for the report
endpoint) and check it end to end, then take it down:

```sh
deploy/local/run-local-test.sh          # add --keep to leave it running
deploy/ci/check-deploy.sh               # shellcheck, compose config, pins
```

Files:

| Path | What |
|---|---|
| `deploy/docker/Dockerfile` | the `thuis` image (cargo-chef, distroless, `thuis healthcheck`) |
| `deploy/backup/` | the `thuis-backup` image: `Dockerfile`, `crontab`, `bin/thuis-backup`, `lib/*.sh` |
| `deploy/truenas/compose.yaml` | the app; `.env.example` is `thuis.env`; `truenas-app.yaml` is the TrueNAS stub; `make-secrets.sh` |
| `deploy/postgres/initdb/` | roles and databases on a fresh `thuis-db` (01, 02 also used by dev and CI; 03 production only) |
| `.github/workflows/backend.yml` (repository root) | the GitHub Actions workflow |
| `deploy/local/` | the local stack test |

`thuis-backup` settings (environment, with defaults): `THUIS_KEEP_RECENT_HOURS`
(48), `THUIS_KEEP_DAILY` (30), `THUIS_KEEP_MONTHLY` (12),
`THUIS_KEEP_PREDUMP_DAYS` (30), `THUIS_CHECK_SUBSET` (5%),
`THUIS_BACKUP_DATABASES` (`thuis pocketid` in compose), `THUIS_REPORT_URL`,
`THUIS_AGENT_TOKEN_FILE`, `THUIS_BACKUP_PGPASSWORD_FILE`, `RESTIC_REPOSITORY`,
`RESTIC_PASSWORD_FILE`, `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`.
