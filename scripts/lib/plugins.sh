# Map changed paths to plugin folder names. Sourced; no side effects.
# REPO_ROOT (default: the current directory) is the checkout the paths are relative to.

# all_plugins: prints every plugins/<name> folder that has a Cargo.toml, one per line, sorted.
all_plugins() {
  local root=${REPO_ROOT:-.} dir
  for dir in "$root"/plugins/*/; do
    if [ -f "${dir}Cargo.toml" ]; then
      basename "$dir"
    fi
  done
}

# paths_to_plugins: reads repository paths on stdin, prints the plugins they touch, sorted and
# unique. plugins/<name>/... maps to <name>; a path every plugin depends on maps to all of them;
# anything else maps to nothing. Only plugins that still exist are printed.
paths_to_plugins() {
  local root=${REPO_ROOT:-.} path name every=0 names=""
  while IFS= read -r path || [ -n "$path" ]; do
    case $path in
      scripts/* | crates/* | .github/workflows/ci.yml | rust-toolchain.toml | rustfmt.toml) every=1 ;;
      plugins/*/*)
        name=${path#plugins/}
        names="$names${name%%/*}"$'\n'
        ;;
    esac
  done
  if [ "$every" = 1 ]; then
    names="$names$(all_plugins)"$'\n'
  fi
  printf '%s' "$names" | sort -u | while IFS= read -r name; do
    if [ -n "$name" ] && [ -f "$root/plugins/$name/Cargo.toml" ]; then
      printf '%s\n' "$name"
    fi
  done
}
