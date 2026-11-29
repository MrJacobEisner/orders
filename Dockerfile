FROM rust:1-bookworm AS build
ARG CARGO_BUILD_JOBS=2
ENV CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS}
WORKDIR /src

# Build dependencies in their own layer so source edits don't rebuild them.
COPY Cargo.toml Cargo.lock ./
RUN mkdir src \
 && echo 'fn main() {}' > src/main.rs \
 && touch src/lib.rs \
 && cargo build --release --locked \
 && rm -rf src

COPY src ./src
RUN touch src/main.rs src/lib.rs && cargo build --release --locked

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates libcap2-bin \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --no-create-home --shell /usr/sbin/nologin orders

COPY --from=build /src/target/release/orders /usr/local/bin/orders
# The binary gets cap_net_bind_service so the non-root user can bind :80
# under `cap_drop: all` + `cap_add: NET_BIND_SERVICE`.
RUN setcap cap_net_bind_service=+ep /usr/local/bin/orders \
 && apt-get purge -y --auto-remove libcap2-bin

USER 10001:10001
ENV PORT=80
EXPOSE 80
ENTRYPOINT ["/usr/local/bin/orders"]
