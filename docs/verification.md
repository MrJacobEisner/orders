# Verification: Rust `sockshop/orders:rust` vs Java `weaveworksdemos/orders:0.4.7`

Date: 2026-11-29. Both services ran side by side against the **real** Sock Shop
`user`, `carts`, `payment` and `shipping` services of a running compose stack
(`weaveworksdemos/user:0.4.4`, `carts:0.4.8`, `payment:0.4.3`, `shipping:0.4.8`),
sharing one fresh `mongo:4.4` database so each service could read the other's data.

## Setup

```sh
NET=baseline_default
docker run -d --name orders-test-db   --network $NET mongo:4.4
docker run -d --name orders-test-rust --network $NET --read-only --cap-drop all --cap-add NET_BIND_SERVICE \
  -e MONGO_URI=mongodb://orders-test-db:27017/data sockshop/orders:rust
docker run -d --name orders-test-java --network $NET --read-only --tmpfs /tmp --cap-drop all --cap-add NET_BIND_SERVICE \
  -e "JAVA_OPTS=-Xms64m -Xmx128m -XX:+UseG1GC -Dspring.zipkin.enabled=false" \
  weaveworksdemos/orders:0.4.7 --db=orders-test-db
```

Payment/shipping were the defaults (`http://payment/paymentAuth`,
`http://shipping/shipping`). The Rust container ran non-root (uid 10001),
read-only, with all capabilities dropped, and bound port 80.

Test data, created through the real services:

1. `POST user/register` → customer `6b0b7826ee11cb00011ace3b`
2. `POST user/addresses`, `POST user/cards`
3. `POST carts/carts/{id}/items` ×3 → cart: 2 × 18.00 + 1 × 15.00 ([cart.json](verification/cart.json))
4. `POST /orders` with `{customer, address, card, items}` links to **each** service.

All requests carried `Host: orders`, as the front-end's do.

## Results

Comparison after normalising ObjectIds, UUIDs, timestamps and the
transport headers (`Date`, `Transfer-Encoding` vs `content-length`,
`X-Application-Context`):

| Request | Status (Rust / Java) | Body |
|---|---|---|
| `POST /orders` (valid) | 201 / 201 | identical ([rust](verification/rust-post.txt), [java](verification/java-post.txt)): total `55.989998`, `id: null` for customer/address/card, item ids and shipment id present |
| `GET /orders/search/customerId?sort=date&custId=…` | 200 / 200 | **byte-identical** (both orders, same order) ([rust](verification/rust-search2.txt), [java](verification/java-search2.txt)) |
| `GET /orders?size=1&sort=date,desc` | 200 / 200 | byte-identical, incl. `first/next/last` links and `page` block |
| `GET /orders?page=0&size=20` | 200 / 200 | byte-identical |
| `GET /orders/{id of Java-created order}` from Rust | 200 | byte-identical to Java's own response ([file](verification/rust-get-javaorder.json)) |
| `GET /orders/{id of Rust-created order}` from Java | 200 | byte-identical to Rust's own response ([file](verification/java-get-rustorder.json)) |
| `GET /orders/000000000000000000000000` | 404 / 404 | empty / empty |
| `GET /`, `GET /orders/search` | 200 / 200 | identical HAL links |
| `GET /health` | 200 / 200 | identical shape, `orders` + `orders-db` `OK` |
| `POST /orders` missing `card` etc. | 406 / 406 | identical (`InvalidOrderException` message) |
| `POST /orders` cart total > 100 (payment declined) | 406 / 406 | identical: `"message":"Payment declined: amount exceeds 100.00"` ([rust](verification/rust-declined.txt), [java](verification/java-declined.txt)) |
| `POST /orders` links to non-existent user/cart | 500 / 500 | identical: `Unable to create order due to unspecified IO error.` |
| `POST /orders` body `garbage` | 400 / 400 | same status/exception; only the parser detail inside `message` differs |

### Stored documents

Both services wrote the same document layout to `data.customerOrder`
([mongo-docs.txt](verification/mongo-docs.txt)): `_id` ObjectId, `_class:
"works.weave.socks.orders.entities.CustomerOrder"`, `customer/address/card`
with `_id: null`, item `_id` as ObjectId, shipment `_id` as UUID string, `date`
as `ISODate`, `total` as double `55.98999786376953` (the Java `float` widened).

### Metrics

[rust-metrics.txt](verification/rust-metrics.txt): `request_duration_seconds`
counts per `service/method/path/status_code`, e.g.
`request_duration_seconds_count{method="POST",path="/orders",service="orders",status_code="201"} 1`.

### MongoDB 3.4

The Rust driver (`mongodb` 3.10, minimum wire version 9 = MongoDB 4.4) cannot
talk to `mongo:3.4`: the server closes the connection during the handshake.
With `MONGO_URI` pointing at a `mongo:3.4` container, `/health` answered after
10 s (server selection timeout, same as Java) with `orders-db: "err"`, and order
requests return 500. The Java 0.4.7 image works unchanged against `mongo:4.4`
(it was used for all comparisons above), so moving `orders-db` to `mongo:4.4`
first allows a gradual cut-over. `cargo test --test mongo` also passed against
`mongo:4.4` and `mongo:7`.

## Known differences

* Metrics label `path` holds the route template (`/orders/{id}`); 0.4.7
  used a `route` label with Spring templates (`/{repository}/{id}`), and the
  JVM/process metrics are not exported.
* `/profile` (ALPS) and Spring Data REST `PUT`/`PATCH /orders/{id}` are not
  implemented (nothing in the Sock Shop uses them); `DELETE /orders/{id}` is.
* JSON parse error messages (400) differ in wording.
* Zipkin tracing (`spring.zipkin.*`) is not supported.
