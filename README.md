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
