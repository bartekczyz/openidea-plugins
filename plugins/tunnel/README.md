Tunnel
======

Port forwarding for localhost: forward a local port (or a local URL) through a secure tunnel and get a public HTTPS link to share. Show a dev server to a teammate, test a webhook or open your app on a phone, ngrok-style, without leaving the IDE. Uses Cloudflare Tunnel quick tunnels (`cloudflared`, free, no account): run **Forward a Port...**, enter `3000` or `localhost:5173`, and the `trycloudflare.com` link is copied to your clipboard.

An [OpenIDEA](https://github.com/l0ng-ai/openidea) plugin. Cloudflare quick tunnels for now; the provider code is a small trait, so other tunnel CLIs can follow.

Usage
-----

1. Start your dev server, then run **Forward a Port...** from the **Tools** menu or Find Action.
2. Enter a port (`5173`), `host:port` or an `http(s)` URL (`https://localhost:8443`). The plugin runs `cloudflared tunnel --no-autoupdate --url <target>` from the project folder.
3. When cloudflared prints its URL (usually within seconds), a notification shows it, with **Copy Link** and **Open in Browser**. The link is already on the clipboard.
4. If the tunnel fails or prints no URL within 30 seconds, the notification says why and offers **Retry**, plus **Open Permissions** or **Install cloudflared** when that is the fix.
5. **Stop All Tunnels** ends the current project's tunnels. Closing the project stops them too.

Anyone with a tunnel's link can open it. A cloudflared `config.yml` with `ingress:` rules overrides `--url` (visitors get 404s), so the plugin warns when it finds one.

Requirements: OpenIDEA with plugin API 1.22 or newer (0.1.59+) and `cloudflared` on PATH ([install](https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/)).

Commands
--------

| Command | What it does |
|---|---|
| **Forward a Port...** (Tools menu) | Asks for a port or URL and opens a tunnel to it. |
| **Stop All Tunnels** | Stops every tunnel of the current project. |
| Copy Tunnel URL, Open Tunnel URL, Retry Tunnel, Open Tunnel Permissions, Install Tunnel CLI | Hidden: the buttons of the notifications. |

Limits
------

- At most 8 tunnels run at once across all projects (the host's limit on a plugin's processes).
- Quick tunnels have no uptime guarantee, allow 200 in-flight requests (then 429) and do not support Server-Sent Events. The URL is new on every start.
- Tunnels live as long as the plugin is loaded. The 1 s poll is a plugin call, which in host v0.1.59 counts as use, so the 5-minute idle reclaim does not stop running tunnels. The lifecycle docs say timers don't keep a plugin alive, so this may change (an explicit keep-alive has been requested upstream). A reclaim would end the tunnels.
- The host stops a plugin's processes without warning cloudflared first, which it handles fine.

Permissions
-----------

| Capability | Why |
|---|---|
| `project.read` | Finds the project's root folder to run tunnels from and to stop them when the project closes. |
| `storage` | Remembers the last port you shared (per project). |
| `clipboard` | Copies a tunnel's public link when it's ready and from Copy Link. |
| `events` | Stops a project's tunnels when the project closes. |
| `process:cloudflared` (optional, high risk) | Runs cloudflared to open a quick tunnel to your local port. |
| `fs.read:` cloudflared config folders (optional) | Detects a cloudflared config with ingress rules, which would change what a quick tunnel serves. |

Without the optional permissions the plugin still works where it can: refused `process:cloudflared` is reported with a button to open the permissions, and skipping the config folders only disables the ingress warning.

Development
-----------

The plugin lives in [`plugins/tunnel`](https://github.com/bartekczyz/openidea-plugins/tree/main/plugins/tunnel) of the [openidea-plugins](https://github.com/bartekczyz/openidea-plugins) monorepo. Run these from `plugins/tunnel`:

~~~sh
rustup target add wasm32-wasip2
cargo test                      # unit tests and MockHost flow tests
cargo clippy --all-targets -- -D warnings
openidea-plugin build           # -> dist/plugin.wasm, validated like an install
openidea-plugin link            # load this folder: Settings › Plugins › Review Permissions… › Allow
~~~

Layout: `src/target.rs`, `provider.rs`, `cloudflare.rs`, `failure.rs`, `tunnel.rs`, `supervisor.rs`, `timer.rs` and `notify.rs` are logic without IDE calls (the supervisor runs over a `TunnelProcess` trait); `src/lib.rs` and `src/host_child.rs` talk to the IDE through the `openidea-plugin` SDK. `tests/fixtures/cloudflared-quick-tunnel.stderr` is reconstructed from upstream cloudflared's output format: cloudflared was not installed when it was recorded, so re-record it from a real run when you can.

License
-------

Apache License 2.0, see [LICENSE](LICENSE).
