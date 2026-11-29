# orders (Rust)

Sock Shop **orders** service rewritten in Rust (axum + mongodb + reqwest) as a drop-in
API-compatible replacement for the original Java/Spring Data REST service.

## API

| Method | Path | Behavior |
|--------|------|----------|
| `POST` | `/orders` | Create order from HAL URI body `{customer, address, card, items}` → **201** or **406** |
| `GET` | `/orders` | List orders (HAL; `_embedded.customerOrders`) |
| `GET` | `/orders/{id}` | Get by id (HAL; `_links.self` / `_links.order`) |
| `GET` | `/orders/search/customerId?custId=` | By customer (supports `sort=date` / `sort=date,desc`) |
| `GET` | `/health` | App + Mongo `{ "health": [...] }` |
| `GET` | `/metrics` | Prometheus text exposition |

### Checkout flow

1. Resolve `customer`, `address`, `card`, and cart `items` URIs (parallel HTTP GETs).
2. Total = Σ(qty × unitPrice) + **4.99** shipping.
3. `POST` payment `http://payment{domain}/paymentAuth`.
4. On decline / invalid payload → **406 Not Acceptable**.
5. `POST` shipping `http://shipping{domain}/shipping`.
6. Persist `customerOrder` document in MongoDB and return HAL resource (**201**).

## Configuration

| Env / property | Default | Meaning |
|----------------|---------|---------|
| `port` / `PORT` | `8082` (Docker `80`) | Listen port |
| `db` | `orders-db` | Mongo hostname used in URI |
| `MONGODB_URI` | `mongodb://${db}:27017/data` | Full Mongo URI |
| `domain` | _(empty)_ | Suffix for payment/shipping hosts (`payment.{domain}`) |
| `http.timeout` / `HTTP_TIMEOUT` | `5` | Upstream HTTP timeout (seconds) |
| `SELF_BASE_URL` | `http://orders` | Base used in HAL `_links` |
| `PAYMENT_URI` / `SHIPPING_URI` | _(derived)_ | Optional absolute overrides |
| `JAVA_OPTS` | _(ignored)_ | Tolerated for Java container drop-in |

## Build

```bash
cargo build --release
```

### Docker

```bash
GROUP=weaveworksdemos COMMIT=dev ./scripts/build.sh
# or:
docker build -t orders:dev .
docker run --rm -p 8082:80 \
  -e db=orders-db \
  -e domain= \
  --network sockshop \
  orders:dev
```

## Test

Unit + HAL helpers:

```bash
cargo test --lib
```

Integration (needs Mongo):

```bash
# e.g. docker run -d --name orders-db -p 27018:27017 mongo:4.4
export MONGODB_URI=mongodb://127.0.0.1:27018/data
cargo test --test api_integration -- --nocapture
```

Seed real documents:

```bash
# mongo 3.x / 4.x shell inside the orders-db container:
docker exec -i orders-db mongo data < scripts/seed_orders.js
```

### Load test

```bash
ORDERS_URL=http://127.0.0.1:8082 REQUESTS=200 CONCURRENCY=20 ./scripts/load_test.sh
# writes /opt/cursor/artifacts/orders-load-test.txt
```

## HAL compatibility notes

- Collection key is **`_embedded.customerOrders`** (Spring Data REST default for `CustomerOrder`).
- Item links use **`_links.order`** (`itemResourceRel = "order"`) plus **`_links.self`**.
- List responses include `_links.{self,profile,search}` and a `page` object.
- Search responses expose `_embedded.customerOrders` for the front-end
  (`/orders/search/customerId?sort=date&custId=...`).
- Order payloads include `id`, `customerId`, nested `customer` / `address` / `card` / `items` /
  `shipment`, `date` (RFC3339), and `total`.

## Legacy Java

The previous Java/Spring sources under `src/main/java` are retained for reference but are no
longer built. The service binary is the Rust `orders` crate.
