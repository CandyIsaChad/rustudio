#!/usr/bin/env bash
# Deploy or update Rustudio Web on an Ubuntu VPS (Vultr / Hetzner / DO / Linode)
# behind Cloudflare Tunnel.
#
# Usage:
#   # Push the locally built dist/ + scripts/ to an SSH host (e.g. `rustudio-web`):
#   tools/web/deploy-vps.sh --local rustudio-web [--with-packs]
#
#   # Or run directly on the VPS to pull an official GitHub Release tarball:
#   sudo tools/web/deploy-vps.sh --release v0.7.6
set -euo pipefail

REPO="${RUSTUDIO_GITHUB_REPO:-rustudio-org/rustudio}"
INSTALL_DIR="${RUSTUDIO_WEB_DIR:-/opt/rustudio-web}"

usage() {
  cat <<EOF
Usage:
  $0 --local <ssh-host> [--with-packs] [--restart | --no-restart]
  $0 --release <tag> [--restart | --no-restart]   (run on the VPS as root)

By default, rustudio-web.service is only restarted when a *.mjs server script
changed (or the service is not running), so static dist/ and mobile.html
deploys do not disconnect live MCP / Team Create sessions.
EOF
  exit 2
}

[[ $# -ge 2 ]] || usage
MODE="$1"
shift

case "$MODE" in
  --local)
    HOST="$1"
    shift
    WITH_PACKS=0
    RESTART_MODE="auto"
    while [[ $# -gt 0 ]]; do
      case "$1" in
        --with-packs) WITH_PACKS=1 ;;
        --restart) RESTART_MODE="always" ;;
        --no-restart) RESTART_MODE="never" ;;
        *) usage ;;
      esac
      shift
    done

    ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
    [[ -f "$ROOT/dist/index.html" ]] || { echo "error: $ROOT/dist/index.html missing; run scripts/build-web-release.sh first" >&2; exit 1; }

    BEFORE_MJS_HASH="$(ssh -o BatchMode=yes "$HOST" "sha256sum '${INSTALL_DIR}/scripts/'*.mjs 2>/dev/null | sort || true")"

    echo "==> Syncing scripts/ to ${HOST}:${INSTALL_DIR}/scripts/"
    rsync -az --delete \
      "$ROOT/scripts/serve-web.mjs" \
      "$ROOT/scripts/tc-udp-relay.mjs" \
      "$ROOT/scripts/mcp-relay.mjs" \
      "$ROOT/scripts/rbx-ws-relay.mjs" \
      "$ROOT/web/mobile.html" \
      "${HOST}:${INSTALL_DIR}/scripts/"

    echo "==> Syncing dist/ (excluding studio packs) to ${HOST}:${INSTALL_DIR}/dist/"
    rsync -az --delete \
      --exclude='studio-*.pack.gz' \
      --exclude='DataModelPatch.rbxm' \
      --exclude='rbx-assets' \
      --exclude='*.tar.gz' \
      --exclude='.trunk-lock' \
      "$ROOT/dist/" "${HOST}:${INSTALL_DIR}/dist/"

    if [[ "$WITH_PACKS" -eq 1 ]]; then
      echo "==> Syncing Studio packs from web/ to ${HOST}:${INSTALL_DIR}/studio-packs/"
      rsync -az --delete \
        "$ROOT/web/studio-boot.pack.gz" \
        "$ROOT/web/studio-extra.pack.gz" \
        "$ROOT/web/studio-coreui.pack.gz" \
        "$ROOT/web/DataModelPatch.rbxm" \
        "$ROOT/web/rbx-assets" \
        "${HOST}:${INSTALL_DIR}/studio-packs/"
    fi

    AFTER_MJS_HASH="$(ssh -o BatchMode=yes "$HOST" "sha256sum '${INSTALL_DIR}/scripts/'*.mjs 2>/dev/null | sort || true")"
    NEED_RESTART=0
    if [[ "$RESTART_MODE" == "always" ]]; then
      NEED_RESTART=1
    elif [[ "$RESTART_MODE" == "auto" && "$BEFORE_MJS_HASH" != "$AFTER_MJS_HASH" ]]; then
      NEED_RESTART=1
    fi

    if [[ "$NEED_RESTART" -eq 1 ]]; then
      echo "==> Fixing ownership and restarting rustudio-web.service on ${HOST} (server scripts changed)"
      ssh -o BatchMode=yes "$HOST" "chown -R rustudio:rustudio '${INSTALL_DIR}' && systemctl restart rustudio-web.service && sleep 1 && curl -fsS http://127.0.0.1:8088/__health"
    else
      echo "==> Fixing ownership on ${HOST} (no restart; static files served live from disk)"
      ssh -o BatchMode=yes "$HOST" "chown -R rustudio:rustudio '${INSTALL_DIR}' && { systemctl is-active --quiet rustudio-web.service || systemctl start rustudio-web.service; } && curl -fsS http://127.0.0.1:8088/__health"
    fi
    echo "==> Deployed successfully to ${HOST}"
    ;;

  --release)
    TAG="$1"
    shift
    RESTART_MODE="auto"
    while [[ $# -gt 0 ]]; do
      case "$1" in
        --restart) RESTART_MODE="always" ;;
        --no-restart) RESTART_MODE="never" ;;
        *) usage ;;
      esac
      shift
    done
    TMP="$(mktemp -d)"
    trap 'rm -rf "$TMP"' EXIT

    BASE_URL="https://github.com/${REPO}/releases/download/${TAG}"
    echo "==> Downloading rustudio-web.tar.gz and SHA256SUMS for ${TAG}"
    curl -fsSL "${BASE_URL}/rustudio-web.tar.gz" -o "${TMP}/rustudio-web.tar.gz"
    curl -fsSL "${BASE_URL}/SHA256SUMS" -o "${TMP}/SHA256SUMS"

    echo "==> Verifying SHA-256 checksum"
    (cd "$TMP" && grep 'rustudio-web.tar.gz' SHA256SUMS | sha256sum -c -)

    echo "==> Extracting release into staging dir"
    mkdir -p "${TMP}/stage"
    tar -xzf "${TMP}/rustudio-web.tar.gz" -C "${TMP}/stage"
    SRC="${TMP}/stage/rustudio-web"
    [[ -d "${SRC}/dist" && -d "${SRC}/scripts" ]] || { echo "error: unexpected archive layout" >&2; exit 1; }

    BEFORE_MJS_HASH="$(sha256sum "${INSTALL_DIR}/scripts/"*.mjs 2>/dev/null | sort || true)"

    echo "==> Swapping dist/ and scripts/ (preserving studio-packs/)"
    rm -rf "${INSTALL_DIR}/dist.new" "${INSTALL_DIR}/scripts.new"
    cp -a "${SRC}/dist" "${INSTALL_DIR}/dist.new"
    cp -a "${SRC}/scripts" "${INSTALL_DIR}/scripts.new"
    chown -R rustudio:rustudio "${INSTALL_DIR}/dist.new" "${INSTALL_DIR}/scripts.new"

    rm -rf "${INSTALL_DIR}/dist.prev" "${INSTALL_DIR}/scripts.prev"
    [[ -d "${INSTALL_DIR}/dist" ]] && mv "${INSTALL_DIR}/dist" "${INSTALL_DIR}/dist.prev"
    [[ -d "${INSTALL_DIR}/scripts" ]] && mv "${INSTALL_DIR}/scripts" "${INSTALL_DIR}/scripts.prev"
    mv "${INSTALL_DIR}/dist.new" "${INSTALL_DIR}/dist"
    mv "${INSTALL_DIR}/scripts.new" "${INSTALL_DIR}/scripts"

    AFTER_MJS_HASH="$(sha256sum "${INSTALL_DIR}/scripts/"*.mjs 2>/dev/null | sort || true)"
    NEED_RESTART=0
    if [[ "$RESTART_MODE" == "always" ]]; then
      NEED_RESTART=1
    elif [[ "$RESTART_MODE" == "auto" && "$BEFORE_MJS_HASH" != "$AFTER_MJS_HASH" ]]; then
      NEED_RESTART=1
    fi

    if [[ "$NEED_RESTART" -eq 1 ]]; then
      systemctl restart rustudio-web.service
      sleep 1
    else
      systemctl is-active --quiet rustudio-web.service || systemctl start rustudio-web.service
    fi
    curl -fsS http://127.0.0.1:8088/__health
    rm -rf "${INSTALL_DIR}/dist.prev" "${INSTALL_DIR}/scripts.prev"
    echo "==> Updated ${INSTALL_DIR} to ${TAG}"
    ;;

  *)
    usage
    ;;
esac
