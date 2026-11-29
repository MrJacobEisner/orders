#!/usr/bin/env bash

set -ev

SCRIPT_DIR=$(dirname "$0")

if [[ -z "$GROUP" ]] ; then
    echo "Cannot find GROUP env var"
    exit 1
fi

if [[ -z "$COMMIT" ]] ; then
    echo "Cannot find COMMIT env var"
    exit 1
fi

CODE_DIR=$(cd "$SCRIPT_DIR/.."; pwd)
docker build \
    --build-arg BUILD_VERSION="$COMMIT" \
    --build-arg COMMIT="$COMMIT" \
    --build-arg BUILD_DATE="$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
    -t "${GROUP}/orders:${COMMIT}" "$CODE_DIR"
