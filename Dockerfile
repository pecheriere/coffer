# The builder always runs on the build host's platform and cross-compiles a
# static musl binary for the requested target with zig as the C compiler and
# linker, so multi-platform builds need no emulation. The Rust version tracks
# rust-toolchain.toml (1.99). No `# syntax=` line: the Dockerfile frontend
# built into BuildKit covers everything used here, so no unpinned frontend
# image is pulled at build time.
FROM --platform=$BUILDPLATFORM rust:1.100.1-alpine3.23@sha256:b9b9d6f45c5f82e9e4fa064028381e9fda9092f38dd880f90d5471355b4711ee AS build

ARG TARGETARCH

# zig is pinned to the version in Alpine 3.23 community, so a repository update
# cannot change the C compiler and linker under a digest-pinned base image.
# perl and make build the vendored OpenSSL that webauthn-rs links.
RUN apk add --no-cache musl-dev perl make zig=0.15.2-r0 \
    && cargo install --locked --version 0.24.0 cargo-zigbuild \
    && rustup target add aarch64-unknown-linux-musl x86_64-unknown-linux-musl

WORKDIR /src

# What keeps the release profile's line tables (Cargo.toml) small. zig cc emits
# full debug information for C unless told not to: tens of MB for OpenSSL,
# SQLite and ring, whose lines a panic does not name. And the debug sections
# are compressed, about 3 to 1; a backtrace reads them only when one is printed.
ENV CFLAGS=-g0
ENV RUSTFLAGS=-Clink-arg=-Wl,--compress-debug-sections=zlib

# Dependencies build in their own layer, from the manifests and Cargo.lock
# only, so the build cache reuses it until a manifest or Cargo.lock changes.
# Each crate gets an empty stub source for this step (the coffer crates' own
# build scripts are not copied yet, so cargo skips them and only the external
# dependencies and their build scripts compile), and the target triple is
# computed once here.
COPY Cargo.toml Cargo.lock ./
COPY crates/domain/Cargo.toml crates/domain/
COPY crates/store/Cargo.toml crates/store/
COPY crates/server/Cargo.toml crates/server/
RUN case "$TARGETARCH" in \
        arm64) echo aarch64-unknown-linux-musl ;; \
        amd64) echo x86_64-unknown-linux-musl ;; \
        *) echo "unsupported architecture: $TARGETARCH" >&2; exit 1 ;; \
    esac > /target-triple \
    && mkdir -p crates/domain/src crates/store/src crates/server/src \
    && touch crates/domain/src/lib.rs crates/store/src/lib.rs \
    && echo 'fn main() {}' > crates/server/src/main.rs \
    && target="$(cat /target-triple)" \
    && cargo zigbuild --release --locked -p coffer-server --features vendored-openssl --target "$target"

COPY crates ./crates

# OpenSSL is built from source and linked statically (vendored-openssl), so
# the image needs no system libssl. The stub build of the coffer crates is
# removed first, so the real sources always compile, whatever their
# timestamps. The final stage has no shell, so its whole filesystem is laid
# out here: /data must be 0700 and owned by the runtime user, which coffer
# checks at startup and Docker copies into a new named volume.
RUN target="$(cat /target-triple)" \
    && cargo clean --release --target "$target" -p coffer-domain -p coffer-store -p coffer-server \
    && cargo zigbuild --release --locked -p coffer-server --features vendored-openssl --target "$target" \
    && install -D -m 0755 "target/$target/release/coffer" /out/rootfs/coffer \
    && install -d -m 0700 -o 65532 -g 65532 /out/rootfs/data

FROM scratch

# coffer verifies the TLS certificates of its providers against this bundle
# (Alpine's ca-certificates-bundle, part of the digest-pinned base image).
COPY --from=build /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt

# Copied as one tree, which keeps each entry's owner and mode. Copying the
# data directory on its own would recreate it with mode 0755.
COPY --from=build /out/rootfs/ /

USER 65532:65532
ENV COFFER_DATA_DIR=/data
ENV COFFER_LISTEN=0.0.0.0:8080
ENV SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt
VOLUME /data
EXPOSE 8080
HEALTHCHECK CMD ["/coffer", "healthcheck"]
ENTRYPOINT ["/coffer"]
CMD ["serve"]
