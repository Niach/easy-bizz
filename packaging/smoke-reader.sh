#!/usr/bin/env bash
# The packaged program reads a scanned invoice, in the process of its own it
# uses for that: smoke-reader.sh <scan.pdf> <command…>.
set -euo pipefail
scan="$1"; shift
answer="$( (echo '{"Suggest":{}}'; cat "$scan") | "$@" read-document | head -c 4000)"
case "$answer" in
  '{"Suggestion":'*'"number":{"value":"R-2841"'*) echo "reads scans" ;;
  *) echo "FAILED: the scan was not read: $answer"; exit 1 ;;
esac
