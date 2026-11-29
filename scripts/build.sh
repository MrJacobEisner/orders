#!/usr/bin/env bash
set -euo pipefail

: "${GROUP:?Set GROUP to the image namespace}"
: "${COMMIT:?Set COMMIT to the image tag}"
repo_dir="$(cd "$(dirname "$0")/.." && pwd)"
docker build -f "$repo_dir/docker/orders/Dockerfile" -t "$GROUP/orders:$COMMIT" "$repo_dir"
