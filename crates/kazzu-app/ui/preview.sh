#!/bin/sh
set -eu
cd "$(dirname "$0")"
case "${1:-mobile}" in
  mobile|desktop) mode="${1:-mobile}"; if [ "$#" -gt 0 ]; then shift; fi ;;
  *) printf 'Uso: %s [mobile|desktop] [opções do slint-viewer]\n' "$0" >&2; exit 2 ;;
esac
if [ "$mode" = desktop ]; then
  printf '{"preview-desktop":true}\n' | slint-viewer . --load-data - "$@"
else
  exec slint-viewer . "$@"
fi
