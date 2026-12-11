# Conventional Commits check. Sourced; no side effects.

CONVENTIONAL_SUBJECT='^(feat|fix|perf|refactor|docs|test|build|ci|chore|style|revert)(\([a-z0-9-]+\))?!?: .+'

# is_conventional_subject <subject>: status 0 when the subject line follows the commit format.
is_conventional_subject() {
  case $1 in
    "Merge "* | 'Revert "'*) return 0 ;;
  esac
  printf '%s\n' "$1" | grep -Eq "$CONVENTIONAL_SUBJECT"
}
