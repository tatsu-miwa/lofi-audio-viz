#!/usr/bin/env bash
set -euo pipefail

APP_NAME="textgroove"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP_DIR="${ROOT}/target/release/${APP_NAME}.app"

cargo build --release --manifest-path "${ROOT}/Cargo.toml"

rm -rf "${APP_DIR}"
mkdir -p "${APP_DIR}/Contents/MacOS" "${APP_DIR}/Contents/Resources"

cp "${ROOT}/target/release/${APP_NAME}" "${APP_DIR}/Contents/MacOS/${APP_NAME}"
cp "${ROOT}/packaging/Info.plist" "${APP_DIR}/Contents/Info.plist"

echo "Built ${APP_DIR}"
