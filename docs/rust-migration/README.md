# orders: Java → Rust migration evidence

The Rust service (`src/`) replaces the Spring Boot service `weaveworksdemos/orders:0.4.7`.
It keeps the same routes, status codes, HAL/JSON shapes (Jackson pretty printing included),
error bodies, timeouts and MongoDB document layout (`customerOrder` collection, `_class`, ObjectId ids).

## 1. Side-by-side compatibility (`compat.sh` → `compat-output.txt`)

Both services ran on `sockshop_default` and called the live `user`, `carts`, `payment` and `shipping` services.
Each had its own `mongo:4.4`. The script normalises ObjectIds, UUIDs, dates, timestamps and host:port, then diffs
status, content type and body.

**24 of 25 requests were byte-identical.** The identical cases included:

| area | requests |
|---|---|
| create | `POST /orders` 201 (two orders: response JSON, field order, `total : 52.989998`) |
| repository reads | `GET /orders` (plain, `page/size/sort`, page beyond end, invalid paging), `GET /orders/{id}` (found, unknown ObjectId → 404, non-ObjectId → 404) |
| search | `/orders/search`, `/orders/search/customerId` (match, no match, no param) |
| Spring Data REST docs | `/`, `/profile`, `/profile/orders` (ALPS) |
| errors | unknown route 404, missing links 406 ×3, `text/plain` body 400, unknown host 500, customer 404 → 500, payment declined → 406 with the payment message |
| health | `/health` (same shape) |

The one remaining difference is deliberate: for a body that is not valid JSON, the 400 response has the same
shape and exception name. Only the `message` text differs, because Java's text contains Jackson internals
(`java.io.PushbackInputStream@…`).

**Cross-read (`cross-read.txt`).** After the Java-written and Rust-written orders were copied into both databases,
`GET /orders` returned the same output from the Java service and from the Rust service. Raw documents from both
implementations have the same layout.

The Java service was also checked against `mongo:4.4`, and it works.

## 2. Tests (`cargo-test-output.txt`)

* **Unit tests (13):** Jackson pretty-printer, Java float rendering/arithmetic, `[\w-]+$` id parsing, sort parsing,
  `X-Forwarded-*` links, config precedence, JSON field order and ids, BSON layout round-trip.
* **Route tests (8, `tests/routes.rs`):** an in-process mock replaces user/carts/payment/shipping. They cover 406
  validation, 400 unreadable bodies, payment declined (including the payment-request shape), 500 on upstream errors
  and timeouts, HAL/ALPS documents, 404/405, `/health` with the DB down, and `/metrics`.
* **MongoDB lifecycle test:** create → raw document check → get → paged list → search → delete → health. It only runs
  when `ORDERS_TEST_MONGO=host:port` is set; it was run against `mongo:4.4`.
* `cargo clippy --all-targets -D warnings` and `cargo fmt --check` are clean.

## 3. Load test (`loadtest.sh` → `loadtest-results.txt`, raw `ab` output in `loadtest-raw/`)

**Test setup**

* Both services had the same limits: `--cpus=1 --memory=512m`, `cap_drop all`, `read_only`, and the compose `JAVA_OPTS`
  for Java. They were tested one after the other.
* Each service had its own `mongo:4.4`, seeded with the same 300 orders. The 3 real customers own 5 orders each; the
  other orders are background rows.
* Before measuring, there was a 10 s read and a 5 s write warm-up (to warm up the JVM's JIT compiler).
* Each run lasted 30 s with `ab -k`.
* `POST /orders` used the real `user` and `carts` services: customer `57a98d98e4b00679b4a830b2` and a cart holding the
  real catalogue items `3395a43e…` (18.00) and `510a0d7e…` (15.00 × 2). Payment and shipping were a separate
  `sockshop/payment:dev` and `weaveworksdemos/shipping:0.4.8` with their own RabbitMQ, so the main stack's
  queue-master was not flooded.

| path | concurrency | Java req/s | Rust req/s | Java p50 / p90 / p99 (ms) | Rust p50 / p90 / p99 (ms) | errors J / R |
|---|---|---|---|---|---|---|
| `GET /orders/search/customerId?custId=…&sort=date` | 50 | 182 | **2502** | 203 / 568 / 1056 | 18 / 29 / 47 | 0 / 0 |
| `GET /orders/{id}` | 50 | 418 | **4529** | 98 / 220 / 453 | 10 / 15 / 22 | 0 / 0 |
| `GET /orders?page=0&size=20` | 50 | 74 | **1037** | 585 / 1234 / 2184 | 44 / 64 / 100 | 0 / 0 |
| `POST /orders` (user + carts + payment + shipping + insert) | 20 | 80 | **289** | 228 / 405 / 636 | 63 / 110 / 213 | 0 / 0 |

| container memory | Java | Rust |
|---|---|---|
| idle, after warm-up | 317 MiB | 4.2 MiB |
| peak under load | 357 MiB | 10.7 MiB |
| idle, after load | 348 MiB | 9.6 MiB |
| image size | 301 MB | 131 MB |

## 4. Known differences vs Java

* **Invalid-JSON 400:** the `message` text differs (see section 1).
* **`PUT` / `PATCH /orders/{id}` and `POST /orders/{id}`:** these Spring Data REST write endpoints are not implemented
  and return 405 with a Spring-style error body. Nothing in the stack uses them. `DELETE /orders/{id}` is implemented
  (204/404).
* **`/metrics`:**
  * It exposes `http_request_duration_seconds{service,method,path,status_code}` and `process_*` metrics.
  * The Java service declared that histogram but never populated it, and it exported JVM and Spring counters
    (`counter_status_*`, `gauge_*`, `jvm_*`), which have no Rust equivalent.
* **`/health`:** the DB check is bounded by the DB timeout (10 s default, `--db.timeout`), the same as Java's server
  selection timeout.
* **Customer address and card lists:** these are written as embedded arrays rather than lazy `@DBRef`s. In practice
  they are always empty (the user service never returns them), so stored documents are identical.
