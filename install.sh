#!/usr/bin/env bash
# Root installer for DriveSyncKDE (Linux — KDE Plasma 6)
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"

MISSING=()
for cmd in cargo cmake g++ systemctl; do
    if ! command -v "$cmd" >/dev/null 2>&1; then
        MISSING+=("$cmd")
    fi
done

if [[ ${#MISSING[@]} -gt 0 ]]; then
    echo "Error: missing required build tools: ${MISSING[*]}" >&2
    echo "See docs/en/installation.md (or docs/it/installazione.md) for KDE Plasma 6 package installation commands." >&2
    exit 1
fi

exec bash "$SCRIPT_DIR/scripts/install-local.sh"
