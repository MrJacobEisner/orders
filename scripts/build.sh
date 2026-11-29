#!/usr/bin/env bash
# Build the orders Docker image (Rust multi-stage Dockerfile).
set -euo pipefail

IMAGE=orders
SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
CODE_DIR=$(cd "$SCRIPT_DIR/.." && pwd)

if [[ -z "${GROUP:-}" ]]; then
    echo "Cannot find GROUP env var"
    exit 1
fi

if [[ -z "${COMMIT:-}" ]]; then
    echo "Cannot find COMMIT env var"
    exit 1
fi

if [[ "$(uname)" == "Darwin" ]]; then
    DOCKER_CMD=docker
else
    DOCKER_CMD="sudo docker"
fi

REPO="${GROUP}/${IMAGE}"
echo "Building ${REPO}:${COMMIT} from ${CODE_DIR}"
$DOCKER_CMD build -t "${REPO}:${COMMIT}" -f "${CODE_DIR}/Dockerfile" "${CODE_DIR}"
