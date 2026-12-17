Tunnel
======

Port forwarding for localhost: forward a local port (or a local URL) through a secure tunnel and get a public HTTPS link to share. Show a dev server to a teammate, test a webhook or open your app on a phone, ngrok-style, without leaving the IDE. Uses Cloudflare Tunnel quick tunnels (`cloudflared`, free, no account) or Microsoft Dev Tunnels (`devtunnel`, private, organization or public links that can keep their URL): run **Forward a Port...**, enter `3000` or `localhost:5173`, pick the provider, and the link is copied to your clipboard.

An [OpenIDEA](https://github.com/l0ng-ai/openidea) plugin. The provider code is a small trait, so other tunnel CLIs can follow.

Usage
-----

1. Start your dev server, then run **Forward a Port...** from the **Tools** menu or Find Action.
2. Enter a port (`5173`), `host:port` or an `http(s)` URL (`https://localhost:8443`), then pick **Cloudflare** or **Dev Tunnels** (the last one you used comes first). With Cloudflare the plugin runs `cloudflared tunnel --no-autoupdate --url <target>` from the project folder; Dev Tunnels is below.
3. When cloudflared prints its URL (usually within seconds), a notification shows it, with **Copy Link** and **Open in Browser**. The link is already on the clipboard.
4. If the tunnel fails or prints no URL within 30 seconds, the notification says why and offers **Retry**, plus **Open Permissions** or **Install cloudflared** when that is the fix.
5. With `lsof` allowed, the ports your own programs listen on are suggested: **Forward a Port...** first offers them (with the process name, skipping ports already forwarded) next to **Enter a port or URL...**. Without `lsof` (not installed, refused, or not macOS/Linux) the suggestions are simply hidden.
6. **Stop All Tunnels** ends the current project's tunnels. Closing the project stops them too.

Anyone with a tunnel's link can open it. A cloudflared `config.yml` with `ingress:` rules overrides `--url` (visitors get 404s), so the plugin warns when it finds one.

Dev Tunnels
-----------

Dev Tunnels shares a port on this computer (`localhost`, `127.0.0.1` or `[::1]`) through a named tunnel of your Microsoft or GitHub account. After the provider, pick:

- **Who can open the link**: **Private** (only you, after signing in), **Tenant** (your Microsoft Entra organization; needs an Entra sign-in) or **Public** (anyone with the link).
- **Tunnel URL**: **New URL each time** (the tunnel is deleted when it stops) or **Keep the same URL** (the tunnel is reused the next time you share the same target from this project, also after an IDE restart).

Each pick remembers your last choice per project. The plugin checks the sign-in with `devtunnel user show`; when you are signed out it asks for **Microsoft account or Entra ID** or **GitHub** and runs `devtunnel user login` (your browser opens), then starts the tunnel. A tunnel that fails because the sign-in expired offers **Sign In to Dev Tunnels**, which signs in and retries it.

The Tunnels window's Forward form doesn't ask: Dev Tunnels uses the project's last choices (Private and a new URL each time at first). When you are signed out it asks how to sign in where it can, else it tells you to sign in from **Forward a Port...**.

A new tunnel runs `devtunnel create`, `devtunnel port create <id>`, for Tenant `devtunnel access create <id> --tenant`, then `devtunnel host <id>` (never `host -p`: the host kills processes without letting a temporary tunnel delete itself). Reusing a kept tunnel with another visibility runs `devtunnel access reset <id>` and then the new access step. The plugin records each tunnel id it created, with its access (unknown while a change may have stopped halfway, so the next reuse resets it again). A kept tunnel counts as kept once it went live. When a tunnel that is not kept stops, fails or its project closes, the plugin runs `devtunnel delete <id> --force`; ids left over because the IDE quit while they ran are deleted the next time the plugin loads.

Visitors of a Dev Tunnels link see an anti-phishing page on their first visit. Microsoft deletes tunnels unused for 30 days: a kept tunnel that expired is forgotten, and Retry creates a new one (with a new URL).

Requirements: OpenIDEA with plugin API 1.22 or newer (0.1.59+) and `cloudflared` on PATH ([install](https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/)) or `devtunnel` on PATH ([install](https://learn.microsoft.com/azure/developer/dev-tunnels/get-started)).

Commands
--------

| Command | What it does |
|---|---|
| **Forward a Port...** (Tools menu) | Offers the ports your programs listen on, or asks for a port or URL, and opens a tunnel to it. |
| **Stop All Tunnels** | Stops every tunnel of the current project. |
| Copy Tunnel URL, Open Tunnel URL, Retry Tunnel, Sign In to Dev Tunnels, Open Tunnel Permissions, Install Tunnel CLI | Hidden: the buttons of the notifications. |

Limits
------

- At most 8 tunnels run at once across all projects (the host's limit on a plugin's processes). A Dev Tunnels sign-in or deletion counts against that limit while it runs; a deletion the host refuses is retried the next time the plugin loads.
- Quick tunnels have no uptime guarantee, allow 200 in-flight requests (then 429) and do not support Server-Sent Events. The URL is new on every start.
- Tunnels live as long as the plugin is loaded. The 1 s poll is a plugin call, which in host v0.1.59 counts as use, so the 5-minute idle reclaim does not stop running tunnels. The lifecycle docs say timers don't keep a plugin alive, so this may change (an explicit keep-alive has been requested upstream). A reclaim would end the tunnels.
- The host stops a plugin's processes without warning cloudflared first, which it handles fine.
- A Dev Tunnels tunnel stopped (or its project closed) while `devtunnel create` still runs may leave one tunnel behind, because its id is not known yet. It expires after 30 days unused.
- Dev Tunnels setup steps (`create`, `port create`, `access`) may take 30 seconds each, and signing in 5 minutes.

Permissions
-----------

| Capability | Why |
|---|---|
| `project.read` | Finds the project's root folder to run tunnels from and to stop them when the project closes. |
| `storage` | Remembers the last port and options you chose (per project), and the Dev Tunnels tunnels it created so it can reuse or delete them. |
| `clipboard` | Copies a tunnel's public link when it's ready and from Copy Link. |
| `events` | Stops a project's tunnels when the project closes. |
| `process:cloudflared` (optional, high risk) | Runs cloudflared to open a quick tunnel to your local port. |
| `process:devtunnel` (optional, high risk) | Runs devtunnel (Microsoft Dev Tunnels) to share a port with a private, organization or public link. |
| `process:lsof` (optional) | Lists the ports your own programs listen on, to suggest them when you forward a port. |
| `fs.read:` cloudflared config folders (optional) | Detects a cloudflared config with ingress rules, which would change what a quick tunnel serves. |

Without the optional permissions the plugin still works where it can: a refused `process:cloudflared` or `process:devtunnel` is reported with a button to open the permissions; skipping `process:lsof` only hides the port suggestions, and skipping the config folders only disables the ingress warning.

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

Layout: `src/target.rs`, `provider.rs`, `cloudflare.rs`, `devtunnel.rs`, `failure.rs`, `tunnel.rs`, `supervisor.rs`, `timer.rs` and `notify.rs` are logic without IDE calls (the supervisor runs over a `TunnelProcess` trait); `src/lib.rs`, `picks.rs`, `store.rs`, `login.rs`, `cleanup.rs` and `host_child.rs` talk to the IDE through the `openidea-plugin` SDK (the sign-in and deletion state machines in `login.rs` and `cleanup.rs` are unit tested over fakes). `tests/fixtures/cloudflared-quick-tunnel.stderr` is reconstructed from upstream cloudflared's output format, and the `devtunnel-*` fixtures from Microsoft's docs and issues: neither CLI was installed when they were recorded, so re-record them from real runs when you can.

License
-------

Apache License 2.0, see [LICENSE](LICENSE).
