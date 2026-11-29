# orders (Rust)

Drop-in Rust replacement for the Sock Shop **orders** microservice, wire-compatible with the
original Spring Boot / Spring Data REST implementation: same HTTP API (including HAL response
shapes, Jackson-style pretty printing and error bodies), same MongoDB database, collection and
document layout (including the `_class` field), and the same downstream calls to the user, carts,
payment and shipping services.

Migration evidence (API diffs vs. the Java service, load tests, MongoDB compatibility notes)
lives in [`docs/migration/`](docs/migration/README.md).

## API

| Endpoint | Description |
| --- | --- |
| `POST /orders` | Create an order from `{customer, address, card, items}` URLs. Fetches the resources, totals the items (+ 4.99 shipping), calls payment, then shipping, persists the order and returns `201` with the order. Payment declines and invalid requests return `406`, like the Java service. |
| `GET /orders` | Paged HAL collection (`page`, `size`, `sort` params) with `_embedded.customerOrders`, `_links` and `page`. |
| `GET /orders/{id}` | Single order in HAL form (`_links.self` / `_links.order`), `404` when absent. |
| `DELETE /orders/{id}` | Remove an order (`204` / `404`). |
| `GET /orders/search` | Search index with the templated `findByCustomerId` link. |
| `GET /orders/search/customerId?custId=` | Orders of one customer (HAL list, insertion order). |
| `GET /health` | `{"health":[{"service":"orders",...},{"service":"orders-db",...}]}`. |
| `GET /metrics` | Prometheus text format; `request_duration_seconds` histogram labelled `service`, `method`, `route`, `status_code` (same route patterns as the Java interceptor). |

## Configuration (environment variables)

| Variable | Default | Notes |
| --- | --- | --- |
| `PORT` | `80` | Listen port. |
| `MONGO_URI` | `mongodb://orders-db:27017/data` | Full URI overrides the parts below. |
| `MONGO_HOST` / `DB` | `orders-db` | MongoDB host (`:27017` appended if missing). |
| `MONGO_DATABASE` | `data` | Database name. |
| `MONGO_TIMEOUT` | `10` (seconds) | Connect/server-selection and per-command timeout (matches the Java `serverSelectionTimeout`). |
| `PAYMENT_HOST` | `payment` | Payment service host; `POST http://{host}{.DOMAIN}/paymentAuth`. |
| `SHIPPING_HOST` | `shipping` | Shipping service host; `POST http://{host}{.DOMAIN}/shipping`. |
| `DOMAIN` | empty | Optional DNS suffix appended to payment/shipping hosts (Java `domain` property). |
| `HTTP_TIMEOUT` | `5` (seconds) | Timeout for every downstream call (Java `http.timeout`). |
| `PROXY_HOST` / `PROXY_PORT` | unset | Optional HTTP proxy for downstream calls (Java `proxy.host`/`proxy.port`). |
| `SERVICE_NAME` | `orders` | `service` label of the metrics histogram. |
| `RUST_LOG` | `info` | Log filter (`tracing_subscriber` env filter). |

Works against MongoDB 3.4 (the Sock Shop stack) through current releases; see
[docs/migration](docs/migration/README.md) for why the official `mongodb` crate could not be used.

## Build

```sh
cargo build --release          # binary: target/release/orders
```

## Test

```sh
cargo test                     # unit + integration tests (mocked downstreams, in-memory store)
ORDERS_TEST_MONGO_URI=mongodb://127.0.0.1:27017/orders_it cargo test   # also run the real-MongoDB tests
cargo clippy --all-targets -- -D warnings
```

## Run

```sh
MONGO_HOST=localhost PORT=8082 ./target/release/orders
```

## Docker

```sh
docker build -t sockshop-rs/orders:dev .
docker run -d --name orders --network sockshop --read-only \
  --cap-drop all --cap-add NET_BIND_SERVICE \
  -e MONGO_HOST=orders-db sockshop-rs/orders:dev
```

The image is a multi-stage build (`rust:1-bookworm` → `debian:bookworm-slim`) running as a
non-root user; the binary carries `cap_net_bind_service=+ep` so it can bind port 80 under
`cap_drop: all` + `cap_add: NET_BIND_SERVICE` with a read-only root filesystem, matching the
Sock Shop compose setup.
