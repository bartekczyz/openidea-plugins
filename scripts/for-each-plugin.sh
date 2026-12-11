#!/usr/bin/env bash
# Usage: for-each-plugin.sh --all | <base-ref> -- <command...>
# Runs <command> in each plugin folder that changed-plugins.sh lists, printing "== <name>" first.
# Every plugin runs; the exit status is 1 if any command failed. The command sees PLUGIN_BASE:
# the base ref, or empty with --all or an unknown base.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
if [ $# -lt 3 ] || [ "$2" != -- ]; then
  echo "usage: for-each-plugin.sh --all | <base-ref> -- <command...>" >&2
  exit 2
fi
selection=$1
shift 2

plugins=$(bash "$here/changed-plugins.sh" "$selection")
PLUGIN_BASE=""
if [ "$selection" != --all ] && git rev-parse --verify --quiet "$selection^{commit}" >/dev/null; then
  PLUGIN_BASE=$selection
fi
export PLUGIN_BASE

if [ -z "$plugins" ]; then
  echo "for-each-plugin: no plugin to check" >&2
  exit 0
fi
root=$(git rev-parse --show-toplevel)
failed=""
for name in $plugins; do
  echo "== $name"
  if ! (cd "$root/plugins/$name" && "$@"); then
    failed="$failed $name"
  fi
done
if [ -n "$failed" ]; then
  echo "for-each-plugin: failed:$failed" >&2
  exit 1
fi
