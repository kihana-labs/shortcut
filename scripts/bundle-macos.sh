#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP_NAME="Shortcut"
BUNDLE_DIR="${ROOT_DIR}/dist/${APP_NAME}.app"
CONTENTS_DIR="${BUNDLE_DIR}/Contents"
MACOS_DIR="${CONTENTS_DIR}/MacOS"
RESOURCES_DIR="${CONTENTS_DIR}/Resources"

echo "Building release binary..."
cargo build --release -p shortcut-app --manifest-path "${ROOT_DIR}/Cargo.toml"

echo "Assembling ${BUNDLE_DIR}..."
rm -rf "${BUNDLE_DIR}"
mkdir -p "${MACOS_DIR}" "${RESOURCES_DIR}/plugins"

cp "${ROOT_DIR}/target/release/shortcut" "${MACOS_DIR}/shortcut"
chmod +x "${MACOS_DIR}/shortcut"

# Bundle curated script plugins alongside the executable.
cp -R "${ROOT_DIR}/plugins/utilities" "${RESOURCES_DIR}/plugins/utilities"
chmod +x "${RESOURCES_DIR}/plugins/utilities/run.py"

cp "${ROOT_DIR}/crates/shortcut-app/Info.plist" "${CONTENTS_DIR}/Info.plist"
cp "${ROOT_DIR}/assets/AppIcon.icns" "${RESOURCES_DIR}/AppIcon.icns"

if command -v codesign >/dev/null 2>&1; then
    echo "Ad-hoc signing ${BUNDLE_DIR}..."
    codesign --force --deep --sign - "${BUNDLE_DIR}"
fi

echo "Done: ${BUNDLE_DIR}"
echo "Launch with: open \"${BUNDLE_DIR}\""
