#!/usr/bin/env bash
# Usage: changed-plugins.sh --all | <base-ref>
# Prints the plugin folders (plugins/<name>) to check, one per line, sorted and unique.
#   --all       every plugin
#   <base-ref>  plugins touched since the merge base with <base-ref>, plus staged and unstaged
#               changes. An unknown <base-ref> (e.g. before the first push) means every plugin.
# Run it from anywhere inside the checkout.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=lib/plugins.sh
. "$here/lib/plugins.sh"

if [ $# -ne 1 ] || [ -z "$1" ]; then
  echo "usage: changed-plugins.sh --all | <base-ref>" >&2
  exit 2
fi
cd "$(git rev-parse --show-toplevel)"
export REPO_ROOT=.

if [ "$1" = --all ]; then
  all_plugins
  exit 0
fi
base=$1
if ! git rev-parse --verify --quiet "$base^{commit}" >/dev/null; then
  echo "changed-plugins: unknown base '$base', checking every plugin" >&2
  all_plugins
  exit 0
fi
{
  git diff --name-only --no-renames "$base...HEAD"
  git diff --name-only --no-renames --cached
  git diff --name-only --no-renames
} | paths_to_plugins
