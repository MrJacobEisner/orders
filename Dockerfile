# syntax=docker/dockerfile:1
# Build: docker build -t weaveworksdemos/orders .
FROM rust:1-bookworm AS build
WORKDIR /src
RUN apt-get update && apt-get install -y --no-install-recommends libcap2-bin && rm -rf /var/lib/apt/lists/*
# Cache dependencies separately from the application sources.
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs && touch src/lib.rs \
    && cargo build --release --locked \
    && rm -rf src
COPY src ./src
RUN touch src/main.rs src/lib.rs && cargo build --release --locked \
    && cp target/release/orders /orders \
    && setcap cap_net_bind_service=+ep /orders

FROM debian:bookworm-slim
RUN groupadd -r -g 10001 myuser && useradd -r -u 10001 -g myuser -s /usr/sbin/nologin myuser
COPY --from=build /orders /usr/local/bin/orders
USER myuser
EXPOSE 80
ENTRYPOINT ["/usr/local/bin/orders"]
CMD ["--port=80"]
