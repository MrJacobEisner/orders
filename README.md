[![ci](https://github.com/MrJacobEisner/orders/actions/workflows/main.yaml/badge.svg)](https://github.com/MrJacobEisner/orders/actions/workflows/main.yaml)

# orders
A microservices-demo service that provides ordering capabilities.

This is a Rust rewrite of the original Spring Boot service. It is a drop-in replacement for
`weaveworksdemos/orders`: same port, routes, status codes, headers, Spring Data REST (HAL)
JSON, MongoDB database/collection/document layout, and `/health` + `/metrics` endpoints.

# API Spec

Checkout the API Spec [here](http://microservices-demo.github.io/api/index?url=https://raw.githubusercontent.com/microservices-demo/orders/master/api-spec/orders.json)

| Method | Path | Description |
| --- | --- | --- |
| `POST` | `/orders` | Create an order from `customer`, `address`, `card` and `items` URIs (201) |
| `GET` | `/orders?page=&size=&sort=` | Paged HAL list (`_embedded.customerOrders`) |
| `GET`/`DELETE` | `/orders/{id}` | Single order |
| `GET` | `/orders/search/customerId?custId=` | Orders for a customer |
| `GET` | `/`, `/orders/search`, `/profile`, `/profile/orders` | Spring Data REST metadata |
| `GET` | `/health` | Service and `orders-db` health |
| `GET` | `/metrics` | Prometheus metrics (`request_duration_seconds`, `process_*`) |

# Build

## Binary
`cargo build --release`

## Docker
`docker build -t weaveworksdemos/orders .` (or `GROUP=weaveworksdemos COMMIT=test ./scripts/build.sh`)

# Test
```
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```
Container/API contract test (Dredd): `./test/test.sh container.py --tag <tag>`

# Run
`cargo run -- --port=8082 --db=localhost`

Configuration (flags `--key=value` or environment variables, same names as the Java service):

| Setting | Default | Description |
| --- | --- | --- |
| `port` | `8082` (`80` in the image) | HTTP listen port |
| `db` | `orders-db` | MongoDB host (`mongodb://<db>:27017/data`) |
| `spring.data.mongodb.uri` | | Full MongoDB URI override |
| `domain` | | Domain suffix for `payment` / `shipping` hosts |
| `http.timeout` | `5` | Downstream call timeout in seconds |
| `proxy.host` / `proxy.port` | | Optional HTTP proxy for downstream calls |

# Use
`curl http://localhost:8082`

# Push
`GROUP=weaveworksdemos COMMIT=test ./scripts/push.sh`
