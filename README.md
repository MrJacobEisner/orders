# orders

A microservices-demo (Sock Shop) service that provides ordering capabilities.

This is a Rust rewrite (axum, tokio, reqwest, the official `mongodb` driver) of
the original Spring Boot / Spring Data REST service. It keeps the HTTP contract,
the MongoDB document layout and the configuration defaults of
`weaveworksdemos/orders:0.4.7`, so it is a drop-in replacement. See
[docs/verification.md](docs/verification.md) for a side-by-side comparison with
the Java service.

![Orders flow](Orders-flow.png)

## API

| Method & path | Description |
|---|---|
| `POST /orders` | Create an order. Body: `{"customer": url, "address": url, "card": url, "items": url}` (links into the user and carts services). Returns `201` with the order. |
| `GET /orders` | All orders, paged Spring Data REST collection (`?page=&size=&sort=date,desc`). |
| `GET /orders/{id}` | One order (HAL resource), `404` with an empty body if unknown. |
| `DELETE /orders/{id}` | Delete an order (`204` / `404`). |
| `GET /orders/search/customerId?custId=..&sort=date` | Orders of a customer (used by the front-end). |
| `GET /orders/search`, `GET /` | HAL link resources. |
| `GET /health` | `{"health":[{"service":"orders","status":"OK","date":..},{"service":"orders-db","status":"OK"\|"err","date":..}]}` |
| `GET /metrics` | Prometheus metrics. |

HAL responses use `application/hal+json;charset=UTF-8`, are pretty-printed like
Jackson, list orders under `_embedded.customerOrders`, and hide `id` properties
(the order id is the last segment of `_links.self.href`). The `POST` response is
the plain entity including `id` fields.

`POST /orders` does exactly what the Java controller did:

1. fetch customer, address and card (HAL) and the cart items (JSON array) concurrently;
2. total = Σ quantity × unitPrice + 4.99 shipping (Java `float` arithmetic);
3. `POST` `{address, card, customer, amount}` to the payment service;
4. `POST` `{id: <uuid>, name: <customerId>}` to the shipping service;
5. store and return the order.

Errors use the Spring Boot error body
(`{"timestamp","status","error","exception","message","path"}`):

| Situation | Status | `message` |
|---|---|---|
| `customer`, `address`, `card` or `items` missing | 406 | `Invalid order request. Order requires customer, address, card and items.` |
| Payment not authorised | 406 | message from the payment service |
| Payment answered with an empty body | 406 | `Unable to parse authorisation packet` |
| An upstream call took longer than `HTTP_TIMEOUT` | 500 | `Unable to create order due to timeout from one of the services.` |
| Upstream unreachable, non-2xx or malformed | 500 | `Unable to create order due to unspecified IO error.` |
| Malformed JSON / non-JSON content type | 400 | |

## Configuration

| Variable | Default | Meaning |
|---|---|---|
| `PORT` | `80` | Listen port. |
| `MONGO_URI` | `mongodb://${DB}/data` | Full MongoDB connection string (database `data`, collection `customerOrder`). |
| `DB` | `orders-db` | MongoDB host (`:27017` appended unless a port is given); used when `MONGO_URI` is unset. |
| `DOMAIN` | *(empty)* | Appended to the default service hosts (`http://payment.<domain>/paymentAuth`). |
| `PAYMENT_URL` | `http://payment/paymentAuth` | Payment authorisation endpoint. |
| `SHIPPING_URL` | `http://shipping/shipping` | Shipping endpoint. |
| `HTTP_TIMEOUT` | `5` | Seconds to wait for each upstream result (Java `http.timeout`). |
| `PROXY_HOST`, `PROXY_PORT` | *(unset)* | Optional HTTP proxy for upstream calls (Java `proxy.host`/`proxy.port`). Standard `HTTP_PROXY` variables are ignored. |
| `RUST_LOG` | `info` | Log filter (`tracing` env-filter syntax). |

MongoDB server selection times out after 10 s (as in the Java service) unless the
URI sets `serverSelectionTimeoutMS`.

**MongoDB version:** the Rust driver requires MongoDB **4.4 or newer**; `mongo:3.4`
is not supported. Use `mongo:4.4` (or newer) for `orders-db`.

## Metrics

`request_duration_seconds` histogram (default buckets 5 ms – 10 s) with labels
`service="orders"`, `method`, `path` (the route template, e.g. `/orders/{id}`)
and `status_code`, recorded for every request that matched a route except
`/metrics`.

## Build

```sh
cargo build --release
```

### Docker

```sh
GROUP=weaveworksdemos COMMIT=test ./scripts/build.sh
# or
docker build -f docker/orders/Dockerfile -t weaveworksdemos/orders .
```

The image is a multi-stage build (Rust → `debian:bookworm-slim`), runs as
uid 10001 and listens on port 80.

## Test

```sh
cargo fmt --check && cargo clippy --all-targets -- -D warnings
cargo test                       # unit + HTTP contract tests (wiremock, in-memory store)

# also run the MongoDB tests
docker run -d --rm --name orders-test-mongo -p 27017:27017 mongo:4.4
ORDERS_TEST_MONGO_URI=mongodb://127.0.0.1:27017/orders_test cargo test
```

## Run

```sh
docker compose up --build
curl http://localhost:8082/health
```

## Push

`GROUP=weaveworksdemos COMMIT=test ./scripts/push.sh`
