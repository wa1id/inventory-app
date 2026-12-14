# The `thuis-backup` image: dumps, off-site copies with restic, the weekly
# restore test, on a supercronic schedule. See deploy/README.md.
#
# Build context: backend/. THUIS_IMAGE is the thuis image of the same commit:
# its binary runs `thuis verify` (and `thuis migrate`) in the restore test.
#
#   docker build -f deploy/backup/Dockerfile -t thuis-backup:local \
#       --build-arg THUIS_IMAGE=thuis:local .
#
# Based on the same postgres:18 image as thuis-db, pinned by digest: pg_dump,
# pg_restore and the throwaway server for the restore test are exactly the
# server's version. restic and supercronic are release binaries, pinned by
# version and verified by SHA-256 below (restic's SHA256SUMS signature was
# checked against key CF8F18F2844575973F79D4E191A6868BD3F7A907 when these
# sums were taken). To update one, change the version and both sums together.

ARG POSTGRES_IMAGE=postgres:18.7-trixie@sha256:64c8b0d31e4ab6ea665e8426ea406a94bf52de3c05b3a4a8bf713704eefa9328
ARG FETCH_IMAGE=debian:trixie-20261123-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
ARG THUIS_IMAGE=thuis:local

FROM ${THUIS_IMAGE} AS thuis

FROM ${FETCH_IMAGE} AS fetch
ARG TARGETARCH
ARG RESTIC_VERSION=0.20.0
ARG RESTIC_SHA256_AMD64=0ccd9fa7885074a24603b051e01bf9bd8b5e45d6a1791e9d9887e9e9372107f7
ARG RESTIC_SHA256_ARM64=1188daded239bccb5952a01d2ad33e77a0d3dc34f9d9fc1e7fdda618d44938ef
ARG SUPERCRONIC_VERSION=0.2.52
ARG SUPERCRONIC_SHA256_AMD64=e618162b8c48b42027460defcfebf68349011c99c65e263a9965623a035be48f
ARG SUPERCRONIC_SHA256_ARM64=24b5a952bd025cb4d49f900b9c68e3d7c525e155296b08457cb9bc6514be2a1d
SHELL ["/bin/bash", "-euo", "pipefail", "-c"]
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl bzip2 \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /fetch
RUN arch="${TARGETARCH:-amd64}"; \
    case "$arch" in \
        amd64) restic_sha="$RESTIC_SHA256_AMD64"; cron_sha="$SUPERCRONIC_SHA256_AMD64" ;; \
        arm64) restic_sha="$RESTIC_SHA256_ARM64"; cron_sha="$SUPERCRONIC_SHA256_ARM64" ;; \
        *) echo "unsupported architecture: $arch" >&2; exit 1 ;; \
    esac; \
    curl -fsSL --retry 3 -o restic.bz2 \
        "https://github.com/restic/restic/releases/download/v${RESTIC_VERSION}/restic_${RESTIC_VERSION}_linux_${arch}.bz2"; \
    echo "${restic_sha}  restic.bz2" | sha256sum --check --strict -; \
    bunzip2 restic.bz2; \
    curl -fsSL --retry 3 -o supercronic \
        "https://github.com/aptible/supercronic/releases/download/v${SUPERCRONIC_VERSION}/supercronic-linux-${arch}"; \
    echo "${cron_sha}  supercronic" | sha256sum --check --strict -; \
    install -D -m 0755 restic /out/restic; \
    install -D -m 0755 supercronic /out/supercronic; \
    /out/restic version

FROM ${POSTGRES_IMAGE} AS runtime
# The TrueNAS apps user. The compose file runs every Thuis container as it,
# so the datasets have one owner; restore-test.sh copes with any other uid.
ARG THUIS_UID=568
ARG THUIS_GID=568
SHELL ["/bin/bash", "-euo", "pipefail", "-c"]
# curl + jq: reports to the API. ca-certificates: TLS to R2.
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl jq \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid "${THUIS_GID}" thuis \
    && useradd --system --uid "${THUIS_UID}" --gid "${THUIS_GID}" \
        --home-dir /nonexistent --no-create-home --shell /usr/sbin/nologin thuis
# Directories first: COPY --chmod would give the parents it creates the
# file's mode, and 0644 directories cannot be entered by the apps user.
RUN install -d -m 0755 /etc/thuis-backup /usr/local/lib/thuis-backup /usr/local/share/thuis-backup
COPY --from=fetch /out/restic /out/supercronic /usr/local/bin/
COPY --from=thuis /usr/local/bin/thuis /usr/local/bin/thuis
COPY --chmod=0755 deploy/backup/bin/thuis-backup /usr/local/bin/thuis-backup
COPY --chmod=0755 deploy/backup/lib/ /usr/local/lib/thuis-backup/
COPY --chmod=0644 deploy/backup/crontab /etc/thuis-backup/crontab
COPY --chmod=0644 deploy/postgres/initdb/01-roles.sql /usr/local/share/thuis-backup/01-roles.sql
RUN supercronic -test /etc/thuis-backup/crontab \
    && su -s /bin/sh thuis -c 'test -r /etc/thuis-backup/crontab && test -r /usr/local/share/thuis-backup/01-roles.sql && test -x /usr/local/lib/thuis-backup/dump.sh' \
    && thuis --version \
    && restic version \
    && pg_dump --version \
    && initdb --version
ENV TZ=Europe/Brussels \
    BACKUP_DIR=/backups \
    FILES_DIR=/files \
    CONFIG_DIR=/config \
    PGHOST=thuis-db \
    PGPORT=5432 \
    PGUSER=thuis_backup \
    THUIS_DB_NAME=thuis \
    THUIS_REPORT_URL=http://thuis-api:8080/api/v1/system/backup-reports \
    THUIS_AGENT_TOKEN_FILE=/run/secrets/backup_agent_token \
    THUIS_BACKUP_PGPASSWORD_FILE=/run/secrets/thuis_backup_password \
    RESTIC_PASSWORD_FILE=/run/secrets/restic_password \
    RESTIC_CACHE_DIR=/backups/.state/restic-cache \
    PATH=/usr/local/bin:/usr/local/sbin:/usr/sbin:/usr/bin:/sbin:/bin:/usr/lib/postgresql/18/bin
USER ${THUIS_UID}:${THUIS_GID}
WORKDIR /tmp
STOPSIGNAL SIGTERM
ENTRYPOINT ["/usr/local/bin/thuis-backup"]
CMD ["cron"]
