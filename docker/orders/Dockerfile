# syntax=docker/dockerfile:1.6
#
# Build from the repository root:
#   docker build -f docker/orders/Dockerfile -t weaveworksdemos/orders .
#
# Behind a TLS-intercepting proxy, pass the proxy as the usual build args
# (HTTPS_PROXY is a predefined build arg) and the proxy CA as an optional secret:
#   docker build --secret id=ca,src=/path/to/ca.crt --build-arg HTTPS_PROXY=... ...

ARG RUST_VERSION=1.97

FROM rust:${RUST_VERSION}-slim-bookworm AS builder

WORKDIR /src

# Download and build dependencies first so they are cached across source changes.
COPY Cargo.toml Cargo.lock ./
RUN --mount=type=secret,id=ca,required=false \
    set -eu; \
    if [ -s /run/secrets/ca ]; then export CARGO_HTTP_CAINFO=/run/secrets/ca SSL_CERT_FILE=/run/secrets/ca; fi; \
    mkdir src && echo 'fn main() {}' > src/main.rs && touch src/lib.rs; \
    cargo fetch --locked; \
    cargo build --release --locked --offline; \
    rm -rf src

COPY src ./src
RUN set -eu; \
    touch src/main.rs src/lib.rs; \
    cargo build --release --locked --offline; \
    cp target/release/orders /usr/local/bin/orders

FROM debian:bookworm-slim

ARG SERVICE_USER=myuser
ARG SERVICE_UID=10001

RUN groupadd --system --gid ${SERVICE_UID} ${SERVICE_USER} \
 && useradd --system --uid ${SERVICE_UID} --gid ${SERVICE_UID} --no-create-home \
      --shell /usr/sbin/nologin ${SERVICE_USER}

COPY --from=builder /usr/local/bin/orders /usr/local/bin/orders

ENV PORT=80 \
    RUST_LOG=info

# Binding port 80 as non-root relies on net.ipv4.ip_unprivileged_port_start=0,
# which Docker (>= 20.10) and containerd set by default; otherwise set PORT=8080.
USER ${SERVICE_UID}:${SERVICE_UID}
EXPOSE 80

ENTRYPOINT ["/usr/local/bin/orders"]
