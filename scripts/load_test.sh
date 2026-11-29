#!/usr/bin/env bash
# Load-test the orders service: health, list, search, create (with mocks), and metrics.
set -euo pipefail

ORDERS_URL="${ORDERS_URL:-http://127.0.0.1:8082}"
REQUESTS="${REQUESTS:-200}"
CONCURRENCY="${CONCURRENCY:-20}"
OUT="${OUT:-/opt/cursor/artifacts/orders-load-test.txt}"
CUST_ID="${CUST_ID:-load-test-customer}"

mkdir -p "$(dirname "$OUT")"

echo "Orders load test" | tee "$OUT"
echo "Target: $ORDERS_URL" | tee -a "$OUT"
echo "Requests: $REQUESTS  Concurrency: $CONCURRENCY" | tee -a "$OUT"
echo "Started: $(date -u +%Y-%m-%dT%H:%M:%SZ)" | tee -a "$OUT"
echo "----" | tee -a "$OUT"

# Sanity checks
for path in /health /orders /orders/search/customerId?custId=${CUST_ID} /metrics; do
  code=$(curl -s -o /tmp/orders_lt_body -w "%{http_code}" "${ORDERS_URL}${path}")
  echo "GET ${path} -> ${code}" | tee -a "$OUT"
done

# Concurrent GETs against list + search + health
run_batch() {
  local n=$1
  local path=$2
  local label=$3
  local start end ok=0 fail=0
  start=$(date +%s%N)
  for ((i=0; i<n; i+=CONCURRENCY)); do
    local batch=$(( n - i < CONCURRENCY ? n - i : CONCURRENCY ))
    for ((j=0; j<batch; j++)); do
      (
        code=$(curl -s -o /dev/null -w "%{http_code}" "${ORDERS_URL}${path}")
        if [[ "$code" == "200" || "$code" == "201" ]]; then
          echo ok
        else
          echo fail
        fi
      ) &
    done
    wait
  done > /tmp/orders_lt_results.$$
  end=$(date +%s%N)
  ok=$(grep -c ok /tmp/orders_lt_results.$$ || true)
  fail=$(grep -c fail /tmp/orders_lt_results.$$ || true)
  rm -f /tmp/orders_lt_results.$$
  local elapsed_ms=$(( (end - start) / 1000000 ))
  local rps=0
  if (( elapsed_ms > 0 )); then
    rps=$(( (ok + fail) * 1000 / elapsed_ms ))
  fi
  echo "${label}: total=$((ok+fail)) ok=${ok} fail=${fail} elapsed_ms=${elapsed_ms} approx_rps=${rps}" | tee -a "$OUT"
}

run_batch "$REQUESTS" "/health" "GET /health"
run_batch "$REQUESTS" "/orders" "GET /orders"
run_batch "$REQUESTS" "/orders/search/customerId?custId=${CUST_ID}&sort=date" "GET /orders/search/customerId"

# Optional create-order path if CREATE_URLS provided (customer,address,card,items)
if [[ -n "${CREATE_BODY:-}" ]]; then
  start=$(date +%s%N)
  ok=0
  fail=0
  for ((i=0; i<REQUESTS; i+=CONCURRENCY)); do
    batch=$(( REQUESTS - i < CONCURRENCY ? REQUESTS - i : CONCURRENCY ))
    for ((j=0; j<batch; j++)); do
      (
        code=$(curl -s -o /dev/null -w "%{http_code}" -X POST \
          -H "Content-Type: application/json" \
          -d "$CREATE_BODY" \
          "${ORDERS_URL}/orders")
        if [[ "$code" == "201" || "$code" == "406" ]]; then
          echo ok
        else
          echo fail
        fi
      ) &
    done
    wait
  done > /tmp/orders_lt_create.$$
  end=$(date +%s%N)
  ok=$(grep -c ok /tmp/orders_lt_create.$$ || true)
  fail=$(grep -c fail /tmp/orders_lt_create.$$ || true)
  rm -f /tmp/orders_lt_create.$$
  elapsed_ms=$(( (end - start) / 1000000 ))
  echo "POST /orders: total=$((ok+fail)) ok=${ok} fail=${fail} elapsed_ms=${elapsed_ms}" | tee -a "$OUT"
fi

echo "----" | tee -a "$OUT"
echo "Finished: $(date -u +%Y-%m-%dT%H:%M:%SZ)" | tee -a "$OUT"
echo "Results written to $OUT"
