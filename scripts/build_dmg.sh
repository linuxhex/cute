#!/bin/bash
set -e

# Configuration
APP_NAME="Panel"
BINARY_NAME="panel"
VERSION="0.1.0"
DMG_NAME="${APP_NAME}-${VERSION}.dmg"
BUILD_DIR="target/release"
BUNDLE_DIR="${BUILD_DIR}/${APP_NAME}.app"
DMG_DIR="${BUILD_DIR}/dmg"

echo "=== Building ${APP_NAME} DMG ==="

# Check if binary exists
if [ ! -f "${BUILD_DIR}/${BINARY_NAME}" ]; then
    echo "Error: Binary not found at ${BUILD_DIR}/${BINARY_NAME}"
    echo "Please run: cargo build --release --features extern_plist,gui"
    exit 1
fi

# Clean up old bundle
rm -rf "${BUNDLE_DIR}"
rm -rf "${DMG_DIR}"
rm -f "${BUILD_DIR}/${DMG_NAME}"

# Create app bundle structure
echo "Creating app bundle..."
mkdir -p "${BUNDLE_DIR}/Contents/MacOS"
mkdir -p "${BUNDLE_DIR}/Contents/Resources"

# Copy binary
cp "${BUILD_DIR}/${BINARY_NAME}" "${BUNDLE_DIR}/Contents/MacOS/${BINARY_NAME}"

# Create Info.plist
cat > "${BUNDLE_DIR}/Contents/Info.plist" << EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key>
    <string>${BINARY_NAME}</string>
    <key>CFBundleIdentifier</key>
    <string>dev.panel.app</string>
    <key>CFBundleName</key>
    <string>${APP_NAME}</string>
    <key>CFBundleVersion</key>
    <string>${VERSION}</string>
    <key>CFBundleShortVersionString</key>
    <string>${VERSION}</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleSignature</key>
    <string>????</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>LSMinimumSystemVersion</key>
    <string>10.15</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundleIconName</key>
    <string>AppIcon</string>
</dict>
</plist>
EOF

# Generate icon using official compile_icon script
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
export REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
source "$REPO_ROOT/script/panel_icon.sh"
apply_panel_app_icon "${BUNDLE_DIR}"

echo "App bundle created at: ${BUNDLE_DIR}"

# Create DMG
echo "Creating DMG..."
mkdir -p "${DMG_DIR}"
cp -R "${BUNDLE_DIR}" "${DMG_DIR}/"

# Create DMG
hdiutil create -volname "${APP_NAME}" -srcfolder "${DMG_DIR}" -ov -format UDZO "${BUILD_DIR}/${DMG_NAME}"

# Clean up
rm -rf "${DMG_DIR}"

echo "=== DMG created successfully ==="
echo "Location: ${BUILD_DIR}/${DMG_NAME}"
ls -lh "${BUILD_DIR}/${DMG_NAME}"
