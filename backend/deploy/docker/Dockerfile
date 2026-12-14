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
#   runtime  distroless: glibc, CA certificates, tzdata, uid 65532, no shell
#
# Base images are pinned by tag and digest. To update one, look the digest up
# (`docker buildx imagetools inspect <image>:<tag>`) and change both. The Rust
# version matches the toolchain CI uses (.github/workflows/backend.yml).

ARG RUST_IMAGE=rust:1.97.1-slim-trixie@sha256:8e8cf8f7fd54a2d23d5a743b3a03f56e26b6c774276c33fa0595111704ebb15c
ARG RUNTIME_IMAGE=gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd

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

FROM ${RUNTIME_IMAGE} AS runtime
# PDF rendering (pdfium-render, returns labels) is added later: copy
# libpdfium.so from a pinned, checksum-verified pdfium-binaries release into
# /usr/local/lib here and point the renderer at it. The cc image already
# carries glibc and libstdc++, which pdfium needs.
COPY --from=builder /out/thuis /usr/local/bin/thuis
# distroless "nonroot": uid/gid 65532, no shell. The TrueNAS compose file
# runs it as the apps user (568) instead, so the datasets have one owner.
USER 65532:65532
ENV THUIS_BIND=0.0.0.0:8080 \
    THUIS_LOG_FORMAT=json
EXPOSE 8080
# No shell or curl in the image: the binary probes its own /readyz.
HEALTHCHECK --interval=30s --timeout=6s --start-period=30s --retries=3 \
    CMD ["/usr/local/bin/thuis", "healthcheck"]
ENTRYPOINT ["/usr/local/bin/thuis"]
CMD ["serve"]
