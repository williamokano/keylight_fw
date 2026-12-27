# Multi-stage build for kl-tool, the Key Light network tool.
# Produces a fully static musl binary on a minimal Alpine runtime so it runs
# anywhere (amd64 / arm64) with a tiny footprint — ideal as an always-on
# `watch` container on a NAS or home server.
#
# The builder runs on the TARGET platform (arm64 under QEMU on an amd64 CI
# runner), so each binary is built with its own native toolchain. We deliberately
# do NOT pin `--platform=$BUILDPLATFORM`: cross-compiling from amd64 would install
# the aarch64 Rust std but keep the host x86 linker, which rejects the aarch64-only
# flag `--fix-cortex-a53-843419`. A native per-arch build avoids that entirely.

FROM rust:1-alpine AS builder
RUN apk add --no-cache musl-dev
WORKDIR /src

# TARGETARCH is provided by buildx (amd64 / arm64); map it to a Rust musl target
# (the native target for this builder, so this is not a cross-compile).
ARG TARGETARCH
RUN case "$TARGETARCH" in \
      amd64) echo x86_64-unknown-linux-musl  > /rust-target ;; \
      arm64) echo aarch64-unknown-linux-musl > /rust-target ;; \
      *) echo "unsupported TARGETARCH=$TARGETARCH" >&2; exit 1 ;; \
    esac && rustup target add "$(cat /rust-target)"

# Cache dependencies first: copy only the manifests the kl-tool build needs.
COPY Cargo.toml Cargo.lock ./
COPY crates/kl-tool/Cargo.toml crates/kl-tool/Cargo.toml
COPY crates/kl-patcher/Cargo.toml crates/kl-patcher/Cargo.toml
RUN mkdir -p crates/kl-tool/src crates/kl-patcher/src \
 && echo 'fn main() {}' > crates/kl-tool/src/main.rs \
 && echo 'fn main() {}' > crates/kl-patcher/src/main.rs \
 && cargo build --release -p kl-tool --target "$(cat /rust-target)" || true

# Now the real sources.
COPY crates/kl-tool/src crates/kl-tool/src
COPY crates/kl-patcher/src crates/kl-patcher/src
RUN touch crates/kl-tool/src/main.rs \
 && cargo build --release -p kl-tool --target "$(cat /rust-target)" \
 && cp "target/$(cat /rust-target)/release/kl-tool" /kl-tool

FROM alpine:3
# su-exec lets the entrypoint drop from root to PUID:PGID (see docker-entrypoint.sh).
RUN apk add --no-cache su-exec
COPY --from=builder /kl-tool /usr/local/bin/kl-tool
COPY docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh
COPY docker-healthcheck.sh /usr/local/bin/docker-healthcheck.sh
RUN chmod +x /usr/local/bin/docker-entrypoint.sh /usr/local/bin/docker-healthcheck.sh
# Health = can we write the log file (if a log dir is mounted); it does NOT probe
# the light, since the light going offline is what we are here to observe.
HEALTHCHECK --interval=60s --timeout=10s --start-period=20s --retries=3 \
    CMD ["/usr/local/bin/docker-healthcheck.sh"]
# The entrypoint drops privileges (default 1000:1000, or PUID/PGID) then runs the
# command, so the full command — kl-tool included — is given via CMD / `command:`.
ENTRYPOINT ["/usr/local/bin/docker-entrypoint.sh"]
# Default: watch forever. Override via `command:` / `docker run ... kl-tool watch --host <ip> --minutes 0`.
CMD ["kl-tool", "watch", "--minutes", "0"]
