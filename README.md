# Sock Shop Orders

The Rust orders service creates an order from the customer's details and cart, authorizes payment, submits the shipment, and persists the result in MongoDB. See [the HTTP specification](api-spec/orders.json).

```sh
cargo test --locked
docker build -f docker/orders/Dockerfile -t sock-shop-orders .
```

The binary defaults to port 8082. The image sets port 80 for Sock Shop service discovery.

| Environment variable | Default |
| --- | --- |
| `PORT` | `8082` for the binary, `80` for the container |
| `MONGO_URI` | `mongodb://orders-db:27017/data` |
| `DOMAIN` | No DNS suffix |
| `USERS_ORIGIN` | `http://user`, with the configured DNS suffix if any |
| `CARTS_ORIGIN` | `http://carts`, with the configured DNS suffix if any |
| `PAYMENT_URL` | `http://payment/paymentAuth`, with the configured DNS suffix if any |
| `SHIPPING_URL` | `http://shipping/shipping`, with the configured DNS suffix if any |
| `HTTP_TIMEOUT` | 5 seconds per upstream HTTP request |

The checkout links must resolve to the configured user and carts origins. The legacy lowercase `db`, `domain`, and `port` environment variables remain supported for the binary. The image sets uppercase `PORT=80`. Existing Spring Data documents in the `customerOrder` collection remain readable, including ObjectIds and BSON dates. For deployments still on MongoDB 3.4, first migrate the orders collection to a supported MongoDB release using a tested data upgrade or export/import. The integration environment uses MongoDB 7.0.

`GET /health` reports the orders service and MongoDB status. `GET /metrics` serves the Prometheus `http_request_duration_seconds` histogram.

Order creation still coordinates three independent services. A failure after successful payment or shipping may require reconciliation before retrying.
