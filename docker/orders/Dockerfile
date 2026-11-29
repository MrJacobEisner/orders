FROM rust:1.88-bookworm AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY rust/ rust/
RUN cargo build --release --locked

FROM debian:bookworm-slim
COPY --from=build /build/target/release/orders /usr/local/bin/orders
ENV PORT=80
EXPOSE 80
USER 10001:10001
ENTRYPOINT ["/usr/local/bin/orders"]
