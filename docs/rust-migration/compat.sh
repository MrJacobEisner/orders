#!/usr/bin/env bash
# Side-by-side compatibility check: Java orders (weaveworksdemos/orders:0.4.7)
# vs Rust orders, both on network sockshop_default with their own mongo:4.4.
# Usage: JAVA=localhost:18201 RUST=localhost:18202 ./compat.sh
set -u
JAVA=${JAVA:-localhost:18201}; RUST=${RUST:-localhost:18202}
CUST=${CUST:-57a98d98e4b00679b4a830b2}; ADDR=${ADDR:-57a98d98e4b00679b4a830b0}; CARD=${CARD:-57a98d98e4b00679b4a830b1}
CART=${CART:-rc-orders-test}
OUT=${OUT:-$(mktemp -d)}; mkdir -p "$OUT"
pass=0; fail=0

norm() {
  sed -E -e "s/localhost:1820[12]/HOST/g" \
    -e 's/[0-9a-f]{24}/OID/g' \
    -e 's/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/UUID/g' \
    -e 's/[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:.]+(Z|\+0000)/DATE/g' \
    -e 's/"timestamp":[0-9]+/"timestamp":TS/g'
}

# req NAME METHOD PATH [BODY] [CONTENT-TYPE]
req() {
  local name=$1 method=$2 path=$3 body=${4:-} ct=${5:-application/json}
  for side in java rust; do
    local host=$JAVA; [ $side = rust ] && host=$RUST
    local args=(-s -X "$method" -o "$OUT/$name.$side.body" -w '%{http_code} %{content_type}\n')
    [ -n "$body" ] && args+=(-H "Content-Type: $ct" --data "$body")
    curl "${args[@]}" "http://$host$path" > "$OUT/$name.$side.head"
    cat "$OUT/$name.$side.head" "$OUT/$name.$side.body" | norm > "$OUT/$name.$side"
  done
  if diff -u "$OUT/$name.java" "$OUT/$name.rust" > "$OUT/$name.diff"; then
    echo "SAME  $method $path ($(cut -c1-3 "$OUT/$name.java.head"))"; pass=$((pass+1))
  else
    echo "DIFF  $method $path"; sed 's/^/      /' "$OUT/$name.diff" | head -20; fail=$((fail+1))
  fi
}

ORDER='{"customer":"http://user/customers/'$CUST'","address":"http://user/addresses/'$ADDR'","card":"http://user/cards/'$CARD'","items":"http://carts/carts/'$CART'/items"}'

req post-ok POST /orders "$ORDER"
req post-ok-2 POST /orders "$ORDER"
req list GET /orders
req list-page GET "/orders?page=1&size=1&sort=date,desc"
req list-page-beyond GET "/orders?page=5&size=1"
req list-bad-paging GET "/orders?page=-1&size=0"
req search GET "/orders/search/customerId?custId=$CUST&sort=date"
req search-none GET "/orders/search/customerId?custId=nobody"
req search-noparam GET "/orders/search/customerId"
req search-index GET /orders/search
req get-missing GET /orders/000000000000000000000000
req get-bad-id GET /orders/xyz
req root GET /
req profile GET /profile
req profile-orders GET /profile/orders
req not-found GET /foo
req post-empty POST /orders '{}'
req post-partial POST /orders '{"customer":"http://user/customers/'$CUST'"}'
req post-null-fields POST /orders '{"customer":null,"address":null,"card":null,"items":null}'
req post-badjson-status POST /orders 'notjson'
req post-textplain POST /orders "$ORDER" text/plain
req post-unknown-host POST /orders '{"customer":"http://user/customers/'$CUST'","address":"http://user/addresses/'$ADDR'","card":"http://user/cards/'$CARD'","items":"http://nohost/items"}'
req post-bad-customer POST /orders '{"customer":"http://user/customers/nonexist","address":"http://user/addresses/'$ADDR'","card":"http://user/cards/'$CARD'","items":"http://carts/carts/'$CART'/items"}'
req post-declined POST /orders '{"customer":"http://user/customers/'$CUST'","address":"http://user/addresses/'$ADDR'","card":"http://user/cards/'$CARD'","items":"http://carts/carts/'$CART'-expensive/items"}'
# GET of a created order
JID=$(jq -r .id "$OUT/post-ok.java.body"); RID=$(jq -r .id "$OUT/post-ok.rust.body")
for side in java rust; do
  host=$JAVA; id=$JID; [ $side = rust ] && { host=$RUST; id=$RID; }
  curl -s -w '\n%{http_code} %{content_type}\n' "http://$host/orders/$id" | norm > "$OUT/get-one.$side"
done
if diff -u "$OUT/get-one.java" "$OUT/get-one.rust" >/dev/null; then echo "SAME  GET /orders/{id}"; pass=$((pass+1)); else echo "DIFF  GET /orders/{id}"; diff "$OUT/get-one.java" "$OUT/get-one.rust" | head; fail=$((fail+1)); fi
echo "health java: $(curl -s http://$JAVA/health | norm)"
echo "health rust: $(curl -s http://$RUST/health | norm)"
echo "RESULT: $pass identical, $fail different (raw outputs in $OUT)"
