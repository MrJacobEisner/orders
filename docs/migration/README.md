# Orders service: Java → Rust migration evidence

Date: 2026-11-29. Baseline: `weaveworksdemos/orders:0.4.7` (Spring Boot 1.4.4 / Spring Data REST,
`mongo:3.4`) running in the `baseline` compose project. Rust service: `sockshop-rs/orders:dev`
run as `orders-rs-svc` on the same `baseline_default` network against `orders-rs-db` (`mongo:3.4`
seeded by `mongodump`/`mongorestore` from `baseline-orders-db-1`, 4 real orders created through
the Sock Shop front-end and the Java orders API).

## MongoDB compatibility

The official Rust MongoDB driver cannot talk to the stack's `mongo:3.4`: `mongodb` 3.10.2 (and
2.x) only speaks OP_MSG, and the handshake against 3.4 fails with
`I/O error: unexpected end of file` (server selection timeout). Officially those driver versions
require MongoDB 3.6+/4.0+.

The service therefore ships a small purpose-built wire-protocol client (`src/mongo.rs`, ~200 LoC
of protocol code on top of the `bson` crate) that negotiates per connection: legacy OP_QUERY
commands on `<db>.$cmd` for servers with `maxWireVersion < 6` (MongoDB ≤ 3.4) and OP_MSG for
newer servers. Verified live against `mongo:3.4` (`MongoDB 3.4.24 (maxWireVersion 5)`) for
`buildInfo`, `insert`, `find` (incl. `getMore` iteration), `count` and `delete`. Limitations:
single host, no authentication/TLS, no replica-set discovery — all fine for the Sock Shop
deployment. Existing Java-written documents round-trip unchanged; documents written by the Rust
service are byte-identical in layout (field order, `_class`, ObjectIds, `_id: null` subdocuments,
`total` as double-of-float, `date` as ISODate) — verified with `mongo` shell inspections and by
the diff suite below.

## Tests

`cargo test` — 24 tests, all passing; `cargo clippy --all-targets -- -D warnings` is clean.

| Suite | Tests | Covers |
| --- | --- | --- |
| unit (lib) | 14 | config/env parsing, Java-exact float totals (`37.989998`, `55.309998`, …), `parseId` regex semantics, Spring Data document layout round-trip, Jackson pretty-printer, HAL/plain JSON, lenient downstream JSON, route-label mapping, pageable parsing, URI parsing, reply error mapping |
| `tests/api.rs` (mocked downstreams, in-memory store) | 8 | order creation happy path (201 body, payment/shipping payloads, persisted layout, HAL read-back), payment decline → 406 with Java's body, empty payment body → 406 "Unable to parse authorisation packet", invalid order → 406, malformed JSON → 400, non-JSON content type → 400, downstream failure → 500 "unspecified IO error", downstream timeout → 500 "timeout from one of the services", HAL listing/paging/link folding, search ignoring `sort` (List query), get/delete by id, health OK/err, metrics labels, 404/405 error shapes |
| `tests/mongo_it.rs` (real MongoDB, `ORDERS_TEST_MONGO_URI`) | 2 | full API round-trip against `mongo:3.4` (insert layout, paging, sorting, search, delete, health), reading a document written by the Java service |

## API diff vs. Java

Both services queried over the docker network with `Host: orders` so link bases match; responses
normalized only for timestamps/dates/UUIDs. **All identical:**

```
GET /orders                                            OK
GET /orders?page=0&size=2                              OK
GET /orders?sort=date,desc&size=1&page=1               OK
GET /orders/{id}          (3 orders)                   OK
GET /orders/doesnotexist  (404, empty body)            OK
GET /orders/search/customerId?sort=date&custId=<user>  OK
GET /orders/search/customerId?custId=nobody            OK
GET /orders/search/customerId                          OK
GET /orders/search                                     OK
GET /                                                  OK
POST /orders {}            → 406 InvalidOrderException        (body identical)
POST /orders (malformed)   → 400 HttpMessageNotReadableException
POST /orders text/plain    → 400 "No suitable HttpMessageConverter…text/plain;charset=UTF-8!"
POST /orders >£100 cart    → 406 PaymentDeclinedException "Payment declined: amount exceeds 100.00" (identical)
GET /nonexistent           → 404 {"status":404,"message":"No message available",...}
PUT /health                → 405 "Request method 'PUT' not supported"
```

Remaining cosmetic differences: hyper sends reason phrases (`HTTP/1.1 406 Not Acceptable` vs
Tomcat's bare `HTTP/1.1 406`) and `Content-Length` instead of chunked encoding, and the Java
service adds an `X-Application-Context` header. Bodies and status codes are identical.

`POST /orders` through the Rust service with real `http://user/…` and `http://carts/…` URLs:
payment authorised (amount `40.309998` = items + 4.99 shipping), `POST /shipping` succeeded and
the shipment task flowed through RabbitMQ `shipping-task` (queue-master consumed it and spawned
a worker at the exact timestamp of the Rust order, `2026-11-29T01:02:21`; `rabbitmqctl
list_queues` shows the queue drains to 0 because queue-master consumes immediately). Order
persisted with the exact Spring Data layout (verified with `mongo` shell, see above).

## Load tests (oha, 20 s, concurrency 40, `--latency-correction`, both containers hit directly by IP)

| Endpoint | Service | Req/s | Avg | Fastest | Slowest | Responses |
| --- | --- | --- | --- | --- | --- | --- |
| `GET /orders/search/customerId?custId=…&sort=date` | Rust | **14 380** | 2.78 ms | 0.17 ms | 36.8 ms | 287 601 × 200 |
| same | Java | 970 | 41.26 ms | 1.79 ms | 567.5 ms | 19 358 × 200 |
| `GET /orders/{id}` | Rust | **26 145** | 1.53 ms | 0.07 ms | 22.9 ms | 522 967 × 200 |
| same | Java | 2 618 | 15.27 ms | 0.80 ms | 255.3 ms | 52 323 × 200 |
| `POST /orders` (10 req, c=2) | Rust | avg 40.6 ms, 10 × 201 | | | | |
| same | Java | avg 51.1 ms, 10 × 201 | | | | |

(The machine runs 4 parallel Rust builds and the full Sock Shop stack; absolute numbers vary,
the ratio is the point. The Java service is capped at `-Xmx128m`.)

## Resources

| | Rust | Java |
| --- | --- | --- |
| `docker stats --no-stream` memory (idle after load) | **5.9 MiB** | 298 MiB |
| Image size | **143 MB** (`sockshop-rs/orders:dev`) | 299 MB (`weaveworksdemos/orders:0.4.7`) |

## Known gaps / deviations

- No Zipkin/Sleuth tracing (the baseline runs with `spring.zipkin.enabled=false`; the front-end
  and other services don't depend on trace headers from orders).
- `/profile/orders` (Spring Data REST ALPS metadata) is not implemented; nothing in the
  front-end or the other services calls it (the `profile` links are present and point to the
  same URLs as Java's).
- MongoDB client: single host, no auth/TLS (matches the stack's `mongo:3.4` deployment).
- Error `message` texts for malformed-JSON 400s are Rust-native (status/exception/path match).
