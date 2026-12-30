Contributing
============

Commits
-------

Use [Conventional Commits](https://www.conventionalcommits.org/) with the plugin folder as scope:

~~~text
fix(git-branch-cleaner): keep branches checked out in a worktree
feat(git-branch-cleaner): add a restore command
ci: cache the plugin CLI
~~~

Allowed types: `feat`, `fix`, `perf`, `refactor`, `docs`, `test`, `build`, `ci`, `chore`, `style`, `revert`. A `!` after the type or scope marks a breaking change. Use no scope for changes outside `plugins/`.

The type decides the next version of the plugin in the scope: `fix` bumps the patch, `feat` the minor and a breaking change the major (the minor while on 0.x).

Versions
--------

Never edit `version` in `plugin.toml` or `Cargo.toml` by hand. Versions are bumped only by the release tooling.
