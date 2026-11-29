# Multi-stage build: compile Rust orders service, ship a slim runtime image on port 80.
FROM rust:1.89-bookworm AS builder
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src ./src
# Build release binary using the locked dependency graph.
RUN cargo build --release --locked

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd -r -u 10001 -m orders
WORKDIR /app
COPY --from=builder /app/target/release/orders /app/orders
USER orders
ENV port=80
# JAVA_OPTS is accepted/ignored for drop-in compatibility with the old Java entrypoint.
ENV JAVA_OPTS=""
EXPOSE 80
ENTRYPOINT ["/app/orders"]
