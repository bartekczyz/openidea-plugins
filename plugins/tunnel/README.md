Tunnel
======

Port forwarding for localhost: forward a local port (or a local URL) through a secure tunnel and get a public HTTPS link to share. Show a dev server to a teammate, test a webhook or open your app on a phone, ngrok-style, without leaving the IDE. Uses Cloudflare Tunnel quick tunnels (`cloudflared`, free, no account), Microsoft Dev Tunnels (`devtunnel`, private, organization or public links that can keep their URL) or Tailscale serve and Funnel (`tailscale`, links for your tailnet or the internet): run **Forward a Port...**, enter `3000` or `localhost:5173`, pick the provider, and the link is copied to your clipboard.

An [OpenIDEA](https://github.com/l0ng-ai/openidea) plugin. The provider code is a small trait, so other tunnel CLIs can follow.

Screenshots
-----------

The Tunnels tool window before the first tunnel, with the three providers:

![Empty Tunnels tool window: "Share a local port with a link" and cards for Cloudflare, Dev Tunnels and Tailscale](https://raw.githubusercontent.com/bartekczyz/openidea-plugins/main/plugins/tunnel/docs/empty-state.png)

**Forward a Port** suggests the ports your programs listen on, with the process, its folder and uptime, this project's first:

![Forward a Port form with a port list showing port, process, folder, "this project" and uptime](https://raw.githubusercontent.com/bartekczyz/openidea-plugins/main/plugins/tunnel/docs/forward-port.png)

Two live tunnels, a private Dev Tunnels link and a public Cloudflare one, with a row expanded to edit it and read the CLI output:

![Tunnels table with a Dev Tunnels and a Cloudflare tunnel, one row expanded with its settings and output](https://raw.githubusercontent.com/bartekczyz/openidea-plugins/main/plugins/tunnel/docs/tunnels.png)

Providers
---------

| Provider | CLI | Account | Who can open the link | URL |
|---|---|---|---|---|
| Cloudflare quick tunnels | `cloudflared` | none | anyone with the link | new on every start |
| Dev Tunnels | `devtunnel` | Microsoft or GitHub (`devtunnel user login`, the plugin offers it) | Private, Tenant or Public | new or kept |
| Tailscale | `tailscale` | Tailscale running and signed in on this machine | Tailnet, or Public through Funnel | new or kept (same HTTPS port) |

Install the CLI of the provider you want:

- `cloudflared`: [downloads](https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/), e.g. `brew install cloudflared`.
- `devtunnel`: [get started](https://learn.microsoft.com/azure/developer/dev-tunnels/get-started), e.g. `brew install --cask devtunnel`.
- `tailscale`: [download](https://tailscale.com/download). The Mac App Store app has the CLI inside the app, see Tailscale below.

Each CLI must be on PATH (or allowed by its full path) and its `process:` permission granted. When a CLI is missing, the notification offers **Install <CLI>**, which opens its install page.

Requirements: OpenIDEA with plugin API 1.22 or newer (0.1.59+).

Versions follow [Semantic Versioning](https://semver.org) since 1.0.0.

Usage
-----

1. Start your dev server, then run **Forward a Port...** from the **Tools** menu or Find Action.
2. Enter a port (`5173`), `host:port` or an `http(s)` URL (`https://localhost:8443`), then pick **Cloudflare**, **Dev Tunnels** or **Tailscale** (the last one you used comes first). With Cloudflare the plugin runs `cloudflared tunnel --no-autoupdate --url <target>` from the project folder; Dev Tunnels and Tailscale are below.
3. When cloudflared prints its URL (usually within seconds), a notification shows it, with **Copy Link** and **Open in Browser**. The link is already on the clipboard.
4. If the tunnel fails or prints no URL within 30 seconds, the notification says why and offers **Retry**, plus **Open Permissions** or **Install cloudflared** when that is the fix.
5. With `lsof` allowed, **Port or URL** in the Tunnels window's Forward form suggests the ports your own programs listen on as you type, with the process name and folder (ports already forwarded are skipped). With `ps` allowed too, each suggestion also shows how long its program has run, and the newest-first order then uses that time instead of a guess from the process id. Ports run from this project's folder come first, then, below a line, the others; each group lists the newest first. System, app and IDE ports (a working folder of `/`, or the IDE and the Claude agent) are hidden unless you type to search for them. **Forward a Port...** offers the same ports next to **Enter a port or URL...**. Without `lsof` (not installed, refused, or not macOS/Linux) the suggestions are simply hidden.
6. **Stop All Tunnels** ends the current project's tunnels. Closing the project stops them too.
7. Tunnels are remembered per project, see Remembered tunnels and auto-start below.

Tunnels window
--------------

The toolbar and the Forward form stay at the top of the window and the list of tunnels scrolls below them (in a very short window the whole window scrolls instead, the toolbar staying pinned). Each row shows the tunnel's status, link and a visibility icon (public or private). Click a row to edit it in place: name, target, provider and options, a note that changes restart a running tunnel, the tunnel's output, and **Remove** (kept apart from the fields). With no tunnels the window explains what tunnels and providers are; once there are tunnels, the (i) button in the toolbar shows the same explanation.

Anyone with a tunnel's link can open it. A cloudflared `config.yml` with `ingress:` rules overrides `--url` (visitors get 404s), so the plugin warns when it finds one.

HTTPS dev servers
-----------------

HTTPS dev servers (self-signed or mkcert) work too. Right before a tunnel starts (also on **Retry**, when it starts with the project and after an edit), a `localhost` or `127.0.0.1` target with no scheme or `http://` is probed with `HEAD https://host:port/` (1.5 s; when that times out, a plain `HEAD http://` decides). A TLS answer, a certificate error or a redirect to another host means https. (`http://` is probed too: http to a TLS port cannot work.) A typed `https://` is never probed or downgraded. `[::1]` and other hosts are not probed: type `https://` for those.

Then each provider connects over https without checking the certificate:

| Provider | How |
|---|---|
| Cloudflare | `cloudflared tunnel --no-tls-verify --url https://...` |
| Dev Tunnels | `devtunnel port create <id> -p <port> --protocol https` |
| Tailscale | `https+insecure://host:port` as the serve target |

cloudflared also switches a running tunnel to https once, when it reports that the origin answered with TLS.

Remembered tunnels and auto-start
---------------------------------

Each project's tunnels are stored in the plugin's storage: name, target, provider, visibility, keep URL and auto-start, not their links or output. After an IDE restart they are back in the Tunnels window, stopped.

A tunnel with **Start when the project opens** starts by itself for the projects open when the IDE starts, and for a project opened later on its first use (a command or the Tunnels window).

Kept Dev Tunnels ids and Tailscale ports are remembered too, so the URL stays the same. **Remove** forgets a tunnel; a kept Dev Tunnels tunnel stays on your account until it expires after 30 days unused.

Dev Tunnels
-----------

Dev Tunnels shares a port on this computer (`localhost`, `127.0.0.1` or `[::1]`) through a named tunnel of your Microsoft or GitHub account. After the provider, pick:

- **Who can open the link**: **Private** (only you, after signing in), **Tenant** (your Microsoft Entra organization; needs an Entra sign-in) or **Public** (anyone with the link).
- **Tunnel URL**: **New URL each time** (the tunnel is deleted when it stops) or **Keep the same URL** (the tunnel is reused the next time you share the same target from this project, also after an IDE restart).

Each pick remembers your last choice per project. The plugin checks the sign-in with `devtunnel user show`; when you are signed out it asks for **Microsoft account or Entra ID** or **GitHub** and runs `devtunnel user login` (your browser opens), then starts the tunnel. A tunnel that fails because the sign-in expired offers **Sign In to Dev Tunnels**, which signs in and retries it.

The Tunnels window's Forward form doesn't ask: Dev Tunnels uses the project's last choices (Private and a new URL each time at first). When you are signed out it asks how to sign in where it can, else it tells you to sign in from **Forward a Port...**.

A new tunnel runs `devtunnel create`, `devtunnel port create <id>`, for Tenant `devtunnel access create <id> --tenant`, then `devtunnel host <id>` (never `host -p`: the host kills processes without letting a temporary tunnel delete itself). Reusing a kept tunnel with another visibility runs `devtunnel access reset <id>` and then the new access step. The plugin records each tunnel id it created, with its access (unknown while a change may have stopped halfway, so the next reuse resets it again). A kept tunnel counts as kept once it went live. When a tunnel that is not kept stops, fails or its project closes, the plugin runs `devtunnel delete <id> --force`; ids left over because the IDE quit while they ran are deleted the next time the plugin loads.

Visitors of a Dev Tunnels link see an anti-phishing page on their first visit. Microsoft deletes tunnels unused for 30 days: a kept tunnel that expired is forgotten, and Retry creates a new one (with a new URL).

Tailscale
---------

Tailscale shares a target through this machine's Tailscale node with `tailscale serve` (tailnet) or `tailscale funnel` (internet), always in the foreground: the plugin never uses `--bg`, so stopping the tunnel (or closing the project) removes the share. Two seconds after a tunnel stops, the plugin checks `tailscale serve status --json` and warns when a background serve config still holds its port, with the command that turns it off. Tailscale must be running and signed in. After the provider, pick:

- **Who can open the link**: **Tailnet** (people and devices in your tailnet) or **Public** (anyone with the link, through Funnel).
- **Tunnel URL**: **New URL each time** (any free HTTPS port) or **Keep the same URL** (the same HTTPS port the next time you share the same target from this project, also after an IDE restart, when it is free).

Each pick remembers your last choice per project; the Tunnels window's Forward form uses them (Tailnet and a new URL at first). The plugin runs `tailscale serve --https=<port> <target>` or `tailscale funnel --https=<port> <target>` from the project folder; a local `https://` target is served as `https+insecure://` (dev servers have self-signed certificates). The link is `https://<machine>.<tailnet>.ts.net` plus `:<port>` unless the port is 443.

Ports: every Tailscale tunnel needs its own HTTPS port on the node. Funnel allows only 443, 8443 and 10000, so at most three Public tunnels run at once; Tailnet tunnels take those first, then 8444 to 8499. When no port is free the start is refused and says so. When another Tailscale config already serves a port (`listener already exists for port`), the failure says how to turn it off, and **Retry** picks another port.

Funnel and HTTPS must be enabled for your tailnet. When they are not, Tailscale prints a link to the admin console: the notification shows it and offers **Open Admin Console**; enable the feature there, then **Retry**. When Tailscale is not running or not signed in, the notification says so and offers **Retry**.

On a Mac with the App Store app, the CLI is inside the app: use the app's Install CLI option, or allow `process:tailscale` with `/Applications/Tailscale.app/Contents/MacOS/Tailscale`. The App Store app refuses targets on other machines (not `localhost`).

Commands
--------

| Command | What it does |
|---|---|
| **Forward a Port...** (Tools menu) | Offers the ports your programs listen on, or asks for a port or URL, and opens a tunnel to it. |
| **Show Tunnels** | Opens the Tunnels window. |
| **Stop All Tunnels** | Stops every tunnel of the current project. |
| Copy Tunnel URL, Open Tunnel URL, Retry Tunnel, Sign In to Dev Tunnels, Open Tailscale Admin Console, Open Tunnel Permissions, Install Tunnel CLI | Hidden: the buttons of the notifications. |

Limits
------

- At most 8 tunnels run at once across all projects (the host's limit on a plugin's processes). A Dev Tunnels sign-in or deletion counts against that limit while it runs; a deletion the host refuses is retried the next time the plugin loads.
- Quick tunnels have no uptime guarantee, allow 200 in-flight requests (then 429) and do not support Server-Sent Events. The URL is new on every start.
- Tunnels live as long as the plugin is loaded. The 1 s poll is a plugin call, which in host v0.1.59 counts as use, so the 5-minute idle reclaim does not stop running tunnels. The lifecycle docs say timers don't keep a plugin alive, so this may change (an explicit keep-alive has been requested upstream). A reclaim would end the tunnels; the plugin's next activation starts the auto-start ones again.
- The host stops a plugin's processes without warning cloudflared first, which it handles fine.
- A Dev Tunnels tunnel stopped (or its project closed) while `devtunnel create` still runs may leave one tunnel behind, because its id is not known yet. It expires after 30 days unused.
- Dev Tunnels setup steps (`create`, `port create`, `access`) may take 30 seconds each, and signing in 5 minutes.
- Auto-started Dev Tunnels skip the up-front sign-in check; a signed-out start fails with **Sign In to Dev Tunnels**.
- If the IDE reclaims the idle plugin and loads it again, auto-start tunnels start again.
- Port suggestions run `lsof` once when the form opens (the previous suggestions show until it answers); a listener bound to a specific LAN address is suggested as localhost.
- The cloudflared, devtunnel and tailscale output parsing was written from docs and sources, not recorded from real runs, so a CLI update may break it (failures then show the CLI output).
- Dev Tunnels with a self-signed https origin is untested.

Permissions
-----------

| Capability | Why |
|---|---|
| `project.read` | Finds the project's root folder to run tunnels from and to stop them when the project closes. |
| `storage` | Remembers each project's tunnels, the last port and options you chose (per project), and the Dev Tunnels tunnels it created so it can reuse or delete them. |
| `clipboard` | Copies a tunnel's public link when it's ready and from Copy Link. |
| `events` | Stops a project's tunnels when the project closes. |
| `net:localhost`, `net:127.0.0.1` (required, loopback only) | Checks whether the local server on a port you share uses https, so the tunnel connects to it the right way. |
| `process:cloudflared` (optional, high risk) | Runs cloudflared to open a quick tunnel to your local port. |
| `process:devtunnel` (optional, high risk) | Runs devtunnel (Microsoft Dev Tunnels) to share a port with a private, organization or public link. |
| `process:tailscale` (optional, high risk) | Runs tailscale serve or funnel to share a port with your tailnet or the internet. |
| `process:lsof` (optional) | Lists the ports your own programs listen on, to suggest them when you forward a port. |
| `process:ps` (optional) | Shows how long each suggested port's program has been running, to tell a fresh dev server from an old one. |
| `fs.read:` cloudflared config folders (optional) | Detects a cloudflared config with ingress rules, which would change what a quick tunnel serves. |

`net:localhost` and `net:127.0.0.1` are required, not optional, because optional medium-risk permissions are unchecked by default in the install dialog, which would leave https detection off for most installs. They only allow requests to this computer (no other host), and the plugin sends one HEAD request per start (a second, plain-http one only when the first timed out).

Without the optional permissions the plugin still works where it can: a refused `process:cloudflared`, `process:devtunnel` or `process:tailscale` is reported with a button to open the permissions; skipping `process:lsof` only hides the port suggestions, skipping `process:ps` only hides the running times, and skipping the config folders only disables the ingress warning.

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

Layout: `src/target.rs`, `provider.rs`, `cloudflare.rs`, `devtunnel.rs`, `tailscale.rs`, `failure.rs`, `tunnel.rs`, `supervisor.rs`, `timer.rs` and `notify.rs` are logic without IDE calls (the supervisor runs over a `TunnelProcess` trait); `src/lib.rs`, `picks.rs`, `store.rs`, `login.rs`, `cleanup.rs` and `host_child.rs` talk to the IDE through the `openidea-plugin` SDK (the sign-in and deletion state machines in `login.rs` and `cleanup.rs` are unit tested over fakes). `tests/fixtures/cloudflared-quick-tunnel.stderr` is reconstructed from upstream cloudflared's output format, the `devtunnel-*` fixtures from Microsoft's docs and issues, and the `tailscale-*` fixtures from the tailscale source: none of these CLIs was installed when they were recorded, so re-record them from real runs when you can.

License
-------

Apache License 2.0, see [LICENSE](LICENSE).
