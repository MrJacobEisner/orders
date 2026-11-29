#!/usr/bin/env bash
# Load test: Java orders (weaveworksdemos/orders:0.4.7) vs Rust orders under
# identical conditions (--cpus=1 --memory=512m, compose security settings,
# own mongo:4.4 each, same seed data, same downstream services).
#
# Containers expected (see README.md "Reproducing"):
#   rc-orders-java -> localhost:18201, rc-orders-rust -> localhost:18202
#   rc-orders-db-java / rc-orders-db-rust (mongo:4.4)
# Read paths hit MongoDB only; the write path (POST /orders) calls the real
# user + carts services of the running stack and a dedicated payment/shipping
# pair (payment.rcorders / shipping.rcorders, own RabbitMQ) so the load test
# does not flood the main stack's shipping queue.
set -euo pipefail
DUR=${DUR:-30}
CUST=${CUST:-57a98d98e4b00679b4a830b2}
OUT=${OUT:-$(dirname "$0")/loadtest-raw}
mkdir -p "$OUT"
ORDER_FILE=$OUT/order.json
cat > "$ORDER_FILE" <<EOF
{"customer":"http://user/customers/$CUST","address":"http://user/addresses/57a98d98e4b00679b4a830b0","card":"http://user/cards/57a98d98e4b00679b4a830b1","items":"http://carts/carts/rc-orders-test/items"}
EOF

seed() { # identical dataset: 300 orders, the 3 real customers own 5 each
  docker exec "rc-orders-db-$1" mongo data --quiet --eval '
    var tpl = db.customerOrder.findOne({customerId: "'"$CUST"'"});
    db.customerOrder.drop();
    var real = ["57a98d98e4b00679b4a830af","57a98d98e4b00679b4a830b2","57a98d98e4b00679b4a830b5"];
    var docs = [];
    for (var i = 0; i < 300; i++) {
      var d = Object.assign({}, tpl); d._id = new ObjectId();
      d.customerId = i < 15 ? real[i % 3] : "background-" + i;
      d.date = new Date(1795900000000 + i * 1000);
      docs.push(d);
    }
    db.customerOrder.insertMany(docs);
    print(db.customerOrder.count());'
}

mem() { docker stats --no-stream --format '{{.MemUsage}}' "$1" | cut -d/ -f1 | tr -d ' '; }

# run_ab SIDE NAME CONCURRENCY URL [POSTFILE]
run_ab() {
  local side=$1 name=$2 c=$3 url=$4 post=${5:-}
  local args=(-k -c "$c" -t "$DUR" -n 10000000 -r)
  [ -n "$post" ] && args+=(-p "$post" -T application/json)
  local peak_file=$OUT/$side-$name.mem
  : > "$peak_file"
  ( while true; do mem "rc-orders-$side" >> "$peak_file"; sleep 1; done ) &
  local sampler=$!
  ab "${args[@]}" "$url" > "$OUT/$side-$name.ab.txt" 2>&1 || true
  kill $sampler; wait $sampler 2>/dev/null || true
  local f=$OUT/$side-$name.ab.txt
  printf '%-5s %-14s c=%-3s rps=%-9s p50=%-5s p90=%-5s p99=%-5s max=%-6s failed=%s non2xx=%s peakmem=%s\n' \
    "$side" "$name" "$c" \
    "$(awk '/Requests per second/{print $4}' "$f")" \
    "$(awk '$1=="50%"{print $2}' "$f")" "$(awk '$1=="90%"{print $2}' "$f")" \
    "$(awk '$1=="99%"{print $2}' "$f")" "$(awk '$1=="100%"{print $2}' "$f")" \
    "$(awk '/Failed requests/{print $3}' "$f")" \
    "$(awk '/Non-2xx responses/{print $3}' "$f" | grep . || echo 0)" \
    "$(sort -h "$peak_file" | tail -1)"
}

for side in java rust; do
  port=18201; [ $side = rust ] && port=18202
  base=http://localhost:$port
  curl -sf -o /dev/null -XPOST -H 'Content-Type: application/json' -d @"$ORDER_FILE" "$base/orders"
  # warm-up (JIT for Java, connection pools for both)
  ab -k -c 10 -t 10 -n 1000000 "$base/orders/search/customerId?custId=$CUST&sort=date" >/dev/null 2>&1 || true
  ab -k -c 5 -t 5 -n 1000000 -p "$ORDER_FILE" -T application/json "$base/orders" >/dev/null 2>&1 || true
  seed $side > /dev/null
  ID=$(curl -s "$base/orders/search/customerId?custId=$CUST" | jq -r '._embedded.customerOrders[0]._links.self.href' | sed 's#.*/##')
  sleep 5
  echo "$side idle-mem-after-warmup=$(mem rc-orders-$side)"
  run_ab $side search 50 "$base/orders/search/customerId?custId=$CUST&sort=date"
  run_ab $side get-by-id 50 "$base/orders/$ID"
  run_ab $side list-page 50 "$base/orders?page=0&size=20"
  run_ab $side post-order 20 "$base/orders" "$ORDER_FILE"
  sleep 5
  echo "$side idle-mem-after-load=$(mem rc-orders-$side)"
done
