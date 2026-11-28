#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP_NAME="Shortcut"
DIST_DIR="${ROOT_DIR}/dist"
BUNDLE_DIR="${DIST_DIR}/${APP_NAME}.app"
CONTENTS_DIR="${BUNDLE_DIR}/Contents"
MACOS_DIR="${CONTENTS_DIR}/MacOS"
RESOURCES_DIR="${CONTENTS_DIR}/Resources"

PACKAGE=false
VERSION=""
CARGO_FLAGS=()

while [[ $# -gt 0 ]]; do
    case "$1" in
        --package)
            PACKAGE=true
            shift
            ;;
        --offline)
            CARGO_FLAGS+=(--offline)
            shift
            ;;
        --version)
            VERSION="${2#v}"
            shift 2
            ;;
        *)
            echo "Unknown argument: $1" >&2
            echo "Usage: $0 [--package] [--offline] [--version <semver>]" >&2
            exit 1
            ;;
    esac
done

if [[ -z "${VERSION}" ]]; then
    VERSION="$(awk -F'"' '/^version[[:space:]]*=[[:space:]]*"/ { print $2; exit }' "${ROOT_DIR}/Cargo.toml")"
fi

ARCH="$(uname -m)"
if [[ "${ARCH}" == "aarch64" ]]; then
    ARCH="arm64"
fi

echo "Building release binary (${APP_NAME} v${VERSION} · ${ARCH})..."
cargo build --release -p shortcut-app --manifest-path "${ROOT_DIR}/Cargo.toml" ${CARGO_FLAGS[@]+"${CARGO_FLAGS[@]}"}

echo "Assembling ${BUNDLE_DIR}..."
rm -rf "${BUNDLE_DIR}"
mkdir -p "${MACOS_DIR}" "${RESOURCES_DIR}/plugins"

cp "${ROOT_DIR}/target/release/shortcut" "${MACOS_DIR}/shortcut"
chmod +x "${MACOS_DIR}/shortcut"

# Bundle curated script plugins alongside the executable.
cp -R "${ROOT_DIR}/plugins/utilities" "${RESOURCES_DIR}/plugins/utilities"
chmod +x "${RESOURCES_DIR}/plugins/utilities/run.py"

cp "${ROOT_DIR}/crates/shortcut-app/Info.plist" "${CONTENTS_DIR}/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString ${VERSION}" "${CONTENTS_DIR}/Info.plist" >/dev/null 2>&1 || true
cp "${ROOT_DIR}/assets/AppIcon.icns" "${RESOURCES_DIR}/AppIcon.icns"

if command -v codesign >/dev/null 2>&1; then
    DEFAULT_CERT="Kihana Shortcut Signing"
    if [[ -n "${CODESIGN_IDENTITY:-}" ]]; then
        SIGN_IDENTITY="${CODESIGN_IDENTITY}"
    elif security find-identity -p codesigning 2>/dev/null | grep -Fq "\"${DEFAULT_CERT}\""; then
        SIGN_IDENTITY="${DEFAULT_CERT}"
    else
        SIGN_IDENTITY="-"
    fi

    echo "Signing ${BUNDLE_DIR} (${SIGN_IDENTITY})..."
    CODESIGN_ARGS=(--force --deep --sign "${SIGN_IDENTITY}")
    # Enable Hardened Runtime + secure timestamp automatically for Apple Developer ID certs.
    if [[ "${SIGN_IDENTITY}" == Developer\ ID\ Application:* ]]; then
        CODESIGN_ARGS+=(--options runtime --timestamp)
    fi
    codesign "${CODESIGN_ARGS[@]}" "${BUNDLE_DIR}"
fi

echo "Built app bundle: ${BUNDLE_DIR}"

if [[ "${PACKAGE}" == "true" ]]; then
    BASE_NAME="${APP_NAME}-${VERSION}-${ARCH}"
    DMG_PATH="${DIST_DIR}/${BASE_NAME}.dmg"
    ZIP_PATH="${DIST_DIR}/${BASE_NAME}.zip"
    SUMS_PATH="${DIST_DIR}/SHA256SUMS.txt"
    DMG_STAGE="${DIST_DIR}/.dmg-stage"

    echo "Packaging ${ZIP_PATH}..."
    rm -f "${ZIP_PATH}"
    ditto -c -k --sequesterRsrc --keepParent "${BUNDLE_DIR}" "${ZIP_PATH}"

    echo "Packaging ${DMG_PATH}..."
    rm -rf "${DMG_STAGE}" "${DMG_PATH}"
    mkdir -p "${DMG_STAGE}"
    cp -R "${BUNDLE_DIR}" "${DMG_STAGE}/${APP_NAME}.app"
    ln -s /Applications "${DMG_STAGE}/Applications"
    hdiutil create \
        -volname "${APP_NAME} ${VERSION}" \
        -srcfolder "${DMG_STAGE}" \
        -ov \
        -format UDZO \
        "${DMG_PATH}" >/dev/null
    rm -rf "${DMG_STAGE}"

    echo "Generating ${SUMS_PATH}..."
    (cd "${DIST_DIR}" && shasum -a 256 "$(basename "${DMG_PATH}")" "$(basename "${ZIP_PATH}")" > "${SUMS_PATH}")

    echo "Release artifacts ready:"
    ls -lh "${DMG_PATH}" "${ZIP_PATH}" "${SUMS_PATH}"
else
    echo "Launch with: open \"${BUNDLE_DIR}\""
fi
