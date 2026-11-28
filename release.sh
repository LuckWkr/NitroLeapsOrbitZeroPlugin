#!/usr/bin/env bash
# Release script for NitroLeaps Orbit Store Plugin.
# Builds release Wasm, packages assets, tags Git, and publishes a GitHub Release.
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
cd "$ROOT"

# Ensure SSH key for GitHub pushes if available
if [ -f "$HOME/.ssh/id_logfile26" ]; then
    export GIT_SSH_COMMAND="ssh -i $HOME/.ssh/id_logfile26"
fi

# Extract version from argument or plugin.json
if [ "${1:-}" != "" ]; then
    VERSION="${1#v}"
else
    if command -v jq >/dev/null 2>&1; then
        VERSION="$(jq -r '.version' plugin.json)"
    else
        VERSION="$(grep -o '"version"[[:space:]]*:[[:space:]]*"[^"]*"' plugin.json | cut -d'"' -f4)"
    fi
fi

if [ -z "$VERSION" ]; then
    echo "ERROR: Could not determine version from plugin.json or argument." >&2
    exit 1
fi

TAG="v${VERSION}"
echo "=== Releasing ${TAG} ==="

# 1. Run unit tests on host target
echo "--> Running unit tests..."
cargo test --target aarch64-apple-darwin

# 2. Build Wasm plugin
echo "--> Building release Wasm plugin..."
./build.sh

TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
DIST_DIR="$TARGET_DIR/dist"
mkdir -p "$DIST_DIR"

# Copy plugin.json and icon assets into dist
cp -f plugin.json "$DIST_DIR/"
[ -f logo.png ] && cp -f logo.png "$DIST_DIR/"
[ -f logo.svg ] && cp -f logo.svg "$DIST_DIR/"

# Create zip archive of release assets
ZIP_NAME="orbit-store-${TAG}.zip"
ZIP_FILE="$DIST_DIR/$ZIP_NAME"
echo "--> Packaging $ZIP_FILE..."
if command -v zip >/dev/null 2>&1; then
    (cd "$DIST_DIR" && zip -q "$ZIP_NAME" orbit-store.wasm plugin.json $([ -f logo.png ] && echo logo.png) $([ -f logo.svg ] && echo logo.svg))
fi

# 3. Git commit & tag
if [ -n "$(git status --porcelain)" ]; then
    echo "--> Committing uncommitted changes..."
    git add .
    git commit -m "release: ${TAG}" || true
fi

if git rev-parse "$TAG" >/dev/null 2>&1; then
    echo "--> Git tag $TAG exists already."
else
    echo "--> Creating Git tag $TAG..."
    git tag -a "$TAG" -m "Release ${TAG}"
fi

echo "--> Pushing commits and tags to GitHub..."
git push origin main --tags

# 4. GitHub Release via gh CLI
if command -v gh >/dev/null 2>&1; then
    echo "--> Publishing GitHub Release ${TAG}..."
    ASSETS=("$DIST_DIR/orbit-store.wasm" "$DIST_DIR/plugin.json")
    [ -f "$ZIP_FILE" ] && ASSETS+=("$ZIP_FILE")

    if gh release create "$TAG" "${ASSETS[@]}" \
            --title "Orbit Store ${TAG}" \
            --notes "NitroLeaps Orbit Store Plugin release ${TAG}." \
            --repo LuckWkr/NitroLeapsOrbitZeroPlugin 2>/dev/null; then
        echo "=== SUCCESS: Published release ${TAG} to GitHub! ==="
    else
        echo "--> Git tag ${TAG} pushed to GitHub successfully. (Release assets packaged at target/dist/)"
    fi
else
    echo "WARNING: gh CLI not found. Created Git tag and pushed."
fi
