# Multi-stage build kept under docker/orders for legacy build scripts.
FROM rust:1.89-bookworm AS builder
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src ./src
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
ENV JAVA_OPTS=""
EXPOSE 80
ENTRYPOINT ["/app/orders"]
