OpenIDEA Plugins
================

[OpenIDEA](https://github.com/l0ng-ai/openidea) plugins by Bartek Czyż. Each plugin is a standalone Rust crate (target `wasm32-wasip2`) in its own folder, released and versioned on its own.

Plugins
-------

| Dir | Id | Description |
|---|---|---|
| [`git-branch-cleaner`](plugins/git-branch-cleaner/README.md) | `bartek.git-branch-cleaner` | Deletes local Git branches with no upstream or a gone upstream. |

Layout
------

~~~text
plugins/<name>/        one plugin: Cargo.toml (own [workspace]), Cargo.lock, plugin.toml, src/, tests/
rustfmt.toml           shared by every plugin (rustfmt looks in parent dirs)
scripts/               changed-plugins.sh, for-each-plugin.sh, check-commit-msg.sh; tests in scripts/tests/run.sh
lefthook.yml           git hooks: rustfmt and script tests (pre-commit), commit format, per-plugin checks (pre-push)
~~~

There is no root Cargo workspace: build, test and run each plugin from its own folder. Plugin id is `bartek.<dir>`.

Setup
-----

See the recipe [Set up a fresh clone](#set-up-a-fresh-clone).

Recipes
-------

`<name>` is a plugin's folder name, e.g. `git-branch-cleaner`.

### Set up a fresh clone

Install the tools a plugin needs.

1. Install the OpenIDEA plugin CLI (pinned to the SDK version the plugins use):
   ```bash
   cargo install --locked --git https://github.com/l0ng-ai/openidea --tag v0.1.59 ide-host --bin openidea-plugin
   ```
2. Add the wasm target:
   ```bash
   rustup target add wasm32-wasip2
   ```
3. Install lefthook (git hooks):
   ```bash
   brew install lefthook
   ```
4. Install cargo-fallow (Rust quality gates):
   ```bash
   cargo install cargo-fallow --locked
   ```
5. Turn on the git hooks (from the repo root):
   ```bash
   lefthook install
   ```

### Run a plugin in the IDE

Load a plugin from its folder without installing it.

1. Build it:
   ```bash
   cd plugins/<name>
   ```
   ```bash
   openidea-plugin build
   ```
2. Link the folder:
   ```bash
   openidea-plugin link
   ```
3. In the IDE: **Settings › Plugins › Reload** (and **Review Permissions… › Allow** the first time).
4. After an edit, run `openidea-plugin build` again; the linked plugin reloads.
5. For plugin logs, start the IDE with `RUST_LOG=info,ide_plugin=trace` in its environment.
6. When done:
   ```bash
   openidea-plugin unlink
   ```

### Add a new plugin

Scaffold a plugin that builds, tests and passes the gates.

1. Scaffold it:
   ```bash
   openidea-plugin new plugins/<name> --id bartek.<name>
   ```
2. In `plugins/<name>`:
   - `Cargo.toml`: set `name = "<name>"`; keep the empty `[workspace]` and the SDK tag `v0.1.59`.
   - Delete the generated `.gitignore` (the root one covers it).
   - Add `LICENSE` and a `README.md`; in `plugin.toml` set `authors`, `license`, `engines.openidea` and `homepage = "https://github.com/bartekczyz/openidea-plugins/tree/main/plugins/<name>"`.
3. Turn on cargo-fallow, ignoring duplication in tests. Add to `Cargo.toml`:
   ```toml
   [workspace.metadata.fallow.dupes]
   production = true
   ```
   then:
   ```bash
   cargo fallow init --write
   ```
4. Check it:
   ```bash
   cargo test
   ```
5. Add a row to the plugins table above.
6. Commit with the message `feat(<name>): initial version`.

### Check before pushing

The `pre-push` hook runs, in each plugin changed since `origin/main` (every plugin when the branch has no `origin/main` yet):
clippy with `-D warnings`, `cargo test`, and `cargo fallow check --fail-on-issues` on the changed files.

1. Run the hook by hand:
   ```bash
   lefthook run pre-push
   ```
2. Or the same for one plugin, in `plugins/<name>`:
   ```bash
   cargo clippy --all-targets -- -D warnings && cargo test && cargo fallow check --fail-on-issues
   ```
3. Script tests (also run by `pre-commit` when `scripts/` changes):
   ```bash
   bash scripts/tests/run.sh
   ```

### Handle a cargo-fallow finding

Fix it, or keep it on purpose. Run these in `plugins/<name>`.

1. Read what the rule means:
   ```bash
   cargo fallow explain <rule>
   ```
2. Apply the automatic fixes (dependencies, visibility); see them first:
   ```bash
   cargo fallow fix --dry-run
   ```
   ```bash
   cargo fallow fix --yes
   ```
3. For an intentional finding, put a comment above the item: `// fallow-ignore-next-line <check> -- <reason>`.
4. A finding cargo-fallow could not judge (exit 2: bad input, the run did not complete) is a failure, not "no findings": fix the cause.
5. Refresh the baseline (`cargo fallow init --write`) only on purpose, never to make a check pass.

### Bump the SDK version

Move every plugin, the CLI and CI to a new `l0ng-ai/openidea` release `<tag>` together.

1. In each `plugins/*/Cargo.toml`, change the `openidea-plugin` dependency's `tag` to `<tag>`, then in each plugin folder:
   ```bash
   cargo update -p openidea-plugin
   ```
2. Change `OPENIDEA_VERSION` in `.github/workflows/ci.yml`, and the `--tag` in this README's "Set up a fresh clone" and "Add a new plugin" recipes.
3. If the plugin API version moved, update `engines.openidea` in each `plugin.toml` and the "Requirements" line of each plugin README.
4. Reinstall the CLI with the new tag ("Set up a fresh clone", step 1), then check that no old tag is left:
   ```bash
   grep -rn 'v0.1.59' --exclude-dir=target --exclude-dir=.superpowers .
   ```
5. Commit each plugin as `build(<name>): bump SDK to <tag>`.

