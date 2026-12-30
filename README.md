OpenIDEA Plugins
================

[OpenIDEA](https://github.com/l0ng-ai/openidea) plugins by Bartek Czyż. Each plugin is a standalone Rust crate (target `wasm32-wasip2`) in its own folder, released and versioned on its own.

Plugins
-------

| Dir | Id | Description |
|---|---|---|
| [`git-branch-cleaner`](plugins/git-branch-cleaner/README.md) | `bartek.git-branch-cleaner` | Deletes local Git branches with no upstream or a gone upstream. |
| [`tunnel`](plugins/tunnel/README.md) | `bartek.tunnel` | Shares a local port with a public or private link through Cloudflare quick tunnels, Microsoft Dev Tunnels or Tailscale. |

Layout
------

~~~text
plugins/<name>/        one plugin: Cargo.toml (own [workspace]), Cargo.lock, plugin.toml, src/, tests/
rustfmt.toml           shared by every plugin (rustfmt looks in parent dirs)
scripts/               changed-plugins.sh, for-each-plugin.sh, check-commit-msg.sh; tests in scripts/tests/run.sh
lefthook.yml           git hooks: rustfmt and script tests (pre-commit), commit format, per-plugin checks (pre-push)
.github/workflows/     ci.yml (checks), release-please.yml (release PRs), release.yml (build, sign, publish)
release-please-*.json  release-please config and the current version of each plugin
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
6. Register it with release-please: in `release-please-config.json` add, under `packages`,
   ```json
   "plugins/<name>": {
     "component": "<name>",
     "extra-files": [{ "type": "toml", "path": "plugin.toml", "jsonpath": "$.version" }]
   }
   ```
   and in `.release-please-manifest.json` add `"plugins/<name>": "0.1.0"` (the version in its `plugin.toml`).
7. Commit with the message `feat(<name>): initial version`. The first release PR follows from the next change.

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
2. Change `OPENIDEA_VERSION` in `.github/workflows/ci.yml` and `.github/workflows/release.yml`, and the `--tag` in this README's "Set up a fresh clone" and "Add a new plugin" recipes.
3. If the plugin API version moved, update `engines.openidea` in each `plugin.toml` and the "Requirements" line of each plugin README.
4. Reinstall the CLI with the new tag ("Set up a fresh clone", step 1), then check that no old tag is left:
   ```bash
   grep -rn 'v0.1.59' --exclude-dir=target --exclude-dir=.superpowers .
   ```
5. Commit each plugin as `build(<name>): bump SDK to <tag>`.

### Release secrets

`release.yml` reads two repository secrets:

- `OIPLUGIN_KEY`: publisher private key used by `openidea-plugin pack`.
- `REGISTRY_TOKEN`: classic personal access token of `bartekczyz` with the `public_repo` and `workflow` scopes (`workflow` because the PR branch is cut from upstream `main`, and pushing a branch that carries changed `.github/workflows` files needs it). It pushes the branch to `bartekczyz/openidea-plugins-registry` and opens the PR on `l0ng-ai/openidea-plugins`. Fine-grained tokens can't: [GitHub does not let them contribute to public repos the user is not a member of](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens#fine-grained-personal-access-tokens-limitations). The release fails early when the secret is empty, fine-grained, rejected by GitHub or missing a scope. Set an expiration and renew before it lapses:
  ```bash
  gh secret set REGISTRY_TOKEN -R bartekczyz/openidea-plugins
  ```
  It prompts for the value. Then retry a failed release ("Retry a failed release").

### Cut a release

Releases come from Conventional Commits; nobody edits a version by hand.

1. Merge commits to `main` with the plugin as scope. `fix` bumps the patch, `feat` the minor and a breaking change (`!`) the major (on 0.x: the minor). `docs`, `test`, `build`, `ci`, `chore`, `refactor` and `style` release nothing on their own.
2. release-please opens (or updates) the PR `chore(main): release <name> <version>`. Review the version and `plugins/<name>/CHANGELOG.md` in it.
3. Merge it. release-please tags `<name>-v<version>`, creates the GitHub release and starts `release.yml` on the tag.
4. `release.yml` checks the tag against `plugin.toml`, tests, builds, signs with `OIPLUGIN_KEY`, runs `openidea-plugin check`, uploads `bartek.<name>-<version>.oiplugin` to the release and opens the registry PR on `l0ng-ai/openidea-plugins` from `bartekczyz/openidea-plugins-registry`. Watch it:
   ```bash
   gh run list --workflow release.yml --limit 3
   ```
5. Check the release asset and the registry PR, then answer review comments there:
   ```bash
   gh release view <name>-v<version>
   ```
   ```bash
   gh pr list -R l0ng-ai/openidea-plugins --author @me
   ```

### Retry a failed release

Run the release again for the same tag. A package already on the release is reused, never rebuilt (its checksum may already be in the registry); an open registry PR gets its branch updated; a version the registry already lists is skipped. So a second run is safe at any point. After fixing `REGISTRY_TOKEN`, a retry reuses the package and only opens the registry PR; if the PR was already opened by hand from the same fork branch, the retry finds it and only updates the branch.

```bash
gh workflow run release.yml --ref <name>-v<version>
```

### Ship a fix for a registry review

A published version never changes; a fix is a new version.

1. Fix it on `main` with `fix(<name>): ...`, then merge the release PR that follows ("Cut a release").
2. The new version gets its own registry PR. Close the old registry PR with a link to the new one, or tell the reviewer there.

### Release by hand (fallback)

When CI can't release. Run from the repo root, with the publisher key outside the repo.

1. Build, pack and check:
   ```bash
   (cd plugins/<name> && openidea-plugin build)
   ```
   ```bash
   openidea-plugin pack plugins/<name> --key <path to key> --publisher bartek
   ```
   ```bash
   openidea-plugin check bartek.<name>-<version>.oiplugin
   ```
2. Upload it to the release of tag `<name>-v<version>`:
   ```bash
   gh release upload <name>-v<version> bartek.<name>-<version>.oiplugin
   ```
3. Get its checksum:
   ```bash
   shasum -a 256 bartek.<name>-<version>.oiplugin
   ```
4. In a clone of `bartekczyz/openidea-plugins-registry`, branch from `l0ng-ai/openidea-plugins` `main`, add to `plugins/bartek.<name>.toml`:
   ```toml
   [[versions]]
   version = "<version>"
   package = "https://github.com/bartekczyz/openidea-plugins/releases/download/<name>-v<version>/bartek.<name>-<version>.oiplugin"
   sha256 = "<checksum>"
   ```
   then push and open the PR to `l0ng-ai/openidea-plugins`.
