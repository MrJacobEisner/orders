#!/usr/bin/env bash
#
# Build the orders Docker image (multi-stage: compiles the Rust crate inside Docker).
#
#   GROUP=weaveworksdemos COMMIT=test ./scripts/build.sh
#
# Extra `docker build` arguments can be passed through DOCKER_BUILD_ARGS, e.g. for a
# TLS-intercepting proxy:
#   DOCKER_BUILD_ARGS="--network host --build-arg HTTPS_PROXY=$HTTPS_PROXY --secret id=ca,src=/path/ca.crt"

IMAGE=orders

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

if [[ "$(uname)" == "Darwin" ]] || docker info >/dev/null 2>&1; then
    DOCKER_CMD=docker
else
    DOCKER_CMD="sudo docker"
fi
CODE_DIR=$(cd "$SCRIPT_DIR/.."; pwd)
echo "$CODE_DIR"

REPO=${GROUP}/${IMAGE}
# shellcheck disable=SC2086
DOCKER_BUILDKIT=1 $DOCKER_CMD build ${DOCKER_BUILD_ARGS} \
    -f "$CODE_DIR/docker/${IMAGE}/Dockerfile" \
    -t "${REPO}:${COMMIT}" \
    "$CODE_DIR"
