# orders

The orders service of the Sock Shop microservices demo, rewritten in Rust (axum + tokio + MongoDB driver). It replaces the Java/Spring Boot `weaveworksdemos/orders` image and is meant to drop straight into the stack.

It keeps from the Java service:
- the same HTTP API
- the same HAL/JSON output
- the same MongoDB document layout (database `data`, collection `customerOrder`)

Evidence (compatibility diff, tests, load test against the Java image) is in [docs/rust-migration](docs/rust-migration/README.md).

![Orders flow](Orders-flow.png)

## API

| method | path | notes |
|---|---|---|
| `POST` | `/orders` | Body: `{"customer","address","card","items"}` URLs. Fetches them (HAL from `user`, JSON from `carts`), calls `payment /paymentAuth`, posts a shipment to `shipping /shipping`, stores the order and returns **201** with the order. Errors: **406** for missing links or a declined payment (message from payment), **400** for an unreadable body, **500** for downstream I/O errors or timeouts (`http.timeout`, 5 s). |
| `GET` | `/orders` | Spring Data REST page (`page`, `size`, `sort`). |
| `GET` / `DELETE` | `/orders/{id}` | Read or delete one order. |
| `GET` | `/orders/search` | Search index (HAL). |
| `GET` | `/orders/search/customerId?custId=` | Orders of one customer, in `_embedded.customerOrders` (used by front-end). |
| `GET` | `/`, `/profile`, `/profile/orders` | Spring Data REST root, profile and ALPS documents. |
| `GET` | `/health` | `{"health":[{"service":"orders",…},{"service":"orders-db",…}]}` |
| `GET` | `/metrics` | Prometheus text format. |

API spec: [api-spec/orders.json](api-spec/orders.json).

## Configuration

Each setting can be given as a Java-style argument or an environment variable. Arguments take precedence.

| argument | env | default |
|---|---|---|
| `--port=N` | `PORT` | `80` |
| `--db=HOST` | `DB` | `orders-db` |
| `--db.port=N` | `DB_PORT` | `27017` |
| `--db.name=NAME` | `DB_NAME` | `data` |
| `--db.timeout=SECS` | `DB_TIMEOUT` | `10` |
| `--domain=D` | `DOMAIN` | empty (payment/shipping hosts become `payment.D`, `shipping.D`) |
| `--http.timeout=SECS` | `HTTP_TIMEOUT` | `5` |
| `--payment.url=URL` | `PAYMENT_URL` | `http://payment/paymentAuth` |
| `--shipping.url=URL` | `SHIPPING_URL` | `http://shipping/shipping` |
| `--proxy.host`, `--proxy.port` | `PROXY_HOST`, `PROXY_PORT` | none |

The log level is set with `RUST_LOG` (default `info`).

## Build

```sh
cargo build --release          # binary: target/release/orders
docker build -t weaveworksdemos/orders .
```

The image is multi-stage: it builds on `rust:1-bookworm` and runs on `debian:bookworm-slim`. It runs as the non-root user `myuser`. The binary has `cap_net_bind_service`, so it can bind port 80 under:
- `cap_drop: all`
- `cap_add: NET_BIND_SERVICE`
- `read_only: true`

## Test

```sh
cargo test                                    # unit + route tests (mocked upstreams)
docker run -d -p 27017:27017 mongo:4.4
ORDERS_TEST_MONGO=127.0.0.1:27017 cargo test  # also runs the MongoDB lifecycle test
cargo clippy --all-targets -- -D warnings && cargo fmt --check
```

The Rust MongoDB driver needs MongoDB 3.6 or newer, so use `mongo:4.4` for `orders-db`.

## Run

```sh
docker run -p 8082:80 --network <stack network> weaveworksdemos/orders --db=orders-db
curl http://localhost:8082/orders
```
