#!/usr/bin/env bash
# PROTOTYPE: the link-page variants (← / → to switch). Starts no
# WhatsApp connection and touches no saved data. Optional: H or I. S simulates a scan, R resets.
set -euo pipefail
cd "$(dirname "$0")/.."
CELER_PROTOTYPE=link CELER_PROTOTYPE_VARIANT="${1:-H}" cargo run
