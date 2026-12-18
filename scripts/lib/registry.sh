# Registry release helpers. Sourced; no side effects.

# registry_token_problem <token>: status 0 and no output when the token looks usable;
# otherwise one line saying why not and status 1. Only the prefix is inspected.
registry_token_problem() {
  case $1 in
    "")
      echo "REGISTRY_TOKEN is not set"
      return 1
      ;;
    github_pat_*)
      echo "REGISTRY_TOKEN is a fine-grained token; GitHub does not let those open pull requests in public repositories you are not a member of. Use a classic token with the public_repo scope (see README \"Release secrets\")."
      return 1
      ;;
  esac
}

# registry_compare_url <registry owner/repo> <fork owner/repo> <branch>: the page that opens
# a pull request from the fork branch into the registry's main by hand.
registry_compare_url() {
  local fork=$2
  printf 'https://github.com/%s/compare/main...%s:%s:%s?expand=1\n' "$1" "${fork%%/*}" "${fork#*/}" "$3"
}
