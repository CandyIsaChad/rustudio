#!/usr/bin/env bash
# Syncs this fork's `ios-kbm-bridge` branch on top of latest `upstream/main`,
# pushes it to your fork, and optionally kicks off a fresh macOS iOS .ipa build.
#
# Usage:
#   scripts/sync-kbm-fork.sh           # fetch upstream + rebase + push
#   scripts/sync-kbm-fork.sh --build   # ...and trigger GitHub Actions ios.yml
set -euo pipefail
cd "$(dirname "$0")/.."

BUILD=0
for arg in "$@"; do
  case "$arg" in
    --build) BUILD=1 ;;
    *) echo "Unknown option: $arg" >&2; exit 2 ;;
  esac
done

echo "[sync] Fetching upstream/main..."
git fetch upstream main
git checkout ios-kbm-bridge
echo "[sync] Rebasing ios-kbm-bridge onto upstream/main..."
git rebase upstream/main
echo "[sync] Pushing ios-kbm-bridge to origin..."
git push --force-with-lease origin ios-kbm-bridge

if [ "$BUILD" = 1 ]; then
  echo "[sync] Triggering iOS IPA workflow on origin..."
  gh workflow run ios.yml --ref ios-kbm-bridge -f target=device
  echo "[sync] Workflow started! Watch with: gh run watch"
fi
