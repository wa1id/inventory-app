# The `thuis` image: the server binary on a minimal runtime.
#
# Build context: backend/ (crates/db include_str!s deploy/postgres/initdb/01-roles.sql).
#
#   docker build -f deploy/docker/Dockerfile -t thuis:local --build-arg CARGO_BUILD_JOBS=4 .
#
# Stages:
#   chef     the Rust toolchain plus cargo-chef
#   planner  reduces the workspace to a dependency recipe
#   builder  compiles the dependencies (a cached layer that changes only with
#            Cargo.toml/Cargo.lock), then the workspace, offline (SQLX_OFFLINE,
#            .sqlx/), --locked
#   pdfium   the pinned pdfium-binaries release (libpdfium.so, for PDF
#            return labels), checksum-verified by BuildKit
#   runtime  distroless: glibc, CA certificates, tzdata, uid 65532, no
#            shell; plus libpdfium.so
#
# Base images are pinned by tag and digest. To update one, look the digest up
# (`docker buildx imagetools inspect <image>:<tag>`) and change both. The Rust
# version matches the toolchain CI uses (.github/workflows/backend.yml).

ARG RUST_IMAGE=rust:1.97.1-slim-trixie@sha256:8e8cf8f7fd54a2d23d5a743b3a03f56e26b6c774276c33fa0595111704ebb15c
ARG RUNTIME_IMAGE=gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd
# pdfium-binaries (github.com/bblanchon/pdfium-binaries), linux x64 glibc
# build. The same version and checksum as scripts/fetch-pdfium.sh
# (deploy/ci/check-deploy.sh compares them); the version also names the
# pdfium-render API feature in Cargo.toml (pdfium_8179).
ARG PDFIUM_VERSION=8179
ARG PDFIUM_SHA256=b4766a6bf2856efbcc6c3cc7d6ae9022bdc6bb36ddc1acdd92d1f1873f773f4b

FROM ${RUST_IMAGE} AS chef
# Parallel rustc jobs. CI runners have 4 cores; on a shared machine pass a
# lower number (--build-arg CARGO_BUILD_JOBS=2).
ARG CARGO_BUILD_JOBS=4
ARG CARGO_CHEF_VERSION=0.1.78
ENV CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS} \
    CARGO_TERM_COLOR=never \
    CARGO_INCREMENTAL=0
RUN cargo install cargo-chef --version "${CARGO_CHEF_VERSION}" --locked \
    && rm -rf "${CARGO_HOME}/registry" "${CARGO_HOME}/git"
WORKDIR /src

FROM chef AS planner
COPY . .
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS builder
# The sqlx query macros read .sqlx/ instead of a live database.
ENV SQLX_OFFLINE=true
COPY --from=planner /src/recipe.json recipe.json
# Dependencies only: this layer is reused until Cargo.toml or Cargo.lock change.
RUN cargo chef cook --release --locked --bin thuis --recipe-path recipe.json
COPY . .
RUN cargo build --release --locked --bin thuis \
    && install -D -m 0755 target/release/thuis /out/thuis \
    && /out/thuis --version

FROM ${RUST_IMAGE} AS pdfium
ARG PDFIUM_VERSION
ARG PDFIUM_SHA256
# BuildKit refuses the download unless its SHA-256 matches.
ADD --checksum=sha256:${PDFIUM_SHA256} \
    https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F${PDFIUM_VERSION}/pdfium-linux-x64.tgz \
    /tmp/pdfium.tgz
RUN [ "$(uname -m)" = x86_64 ] || { echo "only the linux x64 pdfium build is pinned" >&2; exit 1; } \
    && mkdir -p /out \
    && tar -xzf /tmp/pdfium.tgz -C /out lib/libpdfium.so LICENSE VERSION \
    && grep -qx "BUILD=${PDFIUM_VERSION}" /out/VERSION \
    && chmod 0644 /out/lib/libpdfium.so /out/LICENSE

FROM ${RUNTIME_IMAGE} AS runtime
COPY --from=builder /out/thuis /usr/local/bin/thuis
# PDF labels (crates/render): the server runs pdfium in a sandboxed child
# process (`thuis render-worker`). libpdfium.so needs only glibc, which the
# cc image has; its licence travels with it.
COPY --from=pdfium /out/lib/libpdfium.so /usr/local/lib/libpdfium.so
COPY --from=pdfium /out/LICENSE /usr/local/share/doc/pdfium/LICENSE
# distroless "nonroot": uid/gid 65532, no shell. The TrueNAS compose file
# runs it as the apps user (568) instead, so the datasets have one owner.
USER 65532:65532
ENV THUIS_BIND=0.0.0.0:8080 \
    THUIS_LOG_FORMAT=json \
    THUIS_PDFIUM_LIBRARY=/usr/local/lib/libpdfium.so
EXPOSE 8080
# No shell or curl in the image: the binary probes its own /readyz.
HEALTHCHECK --interval=30s --timeout=6s --start-period=30s --retries=3 \
    CMD ["/usr/local/bin/thuis", "healthcheck"]
ENTRYPOINT ["/usr/local/bin/thuis"]
CMD ["serve"]
