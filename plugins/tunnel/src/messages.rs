//! Every user-facing string of the plugin. Ellipses are plain ASCII.

use crate::tunnel::Visibility;

pub const INVALID_TARGET: &str = "Enter a port (1–65535), host:port or an http(s) URL.";
pub const TOO_MANY: &str = "At most 8 tunnels can run at once. Stop one first.";

pub(crate) fn untrusted(program: &str) -> String {
    format!("This project is not trusted, so {program} can't run. Trust the project and try again.")
}

pub(crate) fn not_allowed(program: &str) -> String {
    format!(
        "{program} is not allowed, or it changed since you allowed it (for example after an upgrade). Allow it again in the plugin's permissions."
    )
}

pub(crate) fn not_found(program: &str) -> String {
    format!(
        "{program} was not found when its permission was allowed. Install it, then clear and select its permission again in Settings › Plugins."
    )
}

pub(crate) const PUBLIC_LINK_NOTE: &str = "Anyone with this link can open it.";

pub(crate) const PRIVATE_LINK_NOTE: &str = "Only you can open it, after signing in to Dev Tunnels.";
pub(crate) const TENANT_LINK_NOTE: &str = "People in your Microsoft Entra organization can open it, after signing in.";
pub(crate) const DEVTUNNEL_PUBLIC_NOTE: &str =
    "Anyone with this link can open it. Visitors see a Dev Tunnels warning page on their first visit.";
pub const LOCAL_ONLY: &str = "Dev Tunnels can share only a port on this computer (localhost).";
pub(crate) const NO_TUNNEL_ID: &str = "devtunnel created no tunnel id.";

pub(crate) const NOT_RETRYABLE: &str = "Only a stopped or failed tunnel can be started again.";

pub(crate) fn exited(program: &str, code: i32, last_line: Option<&str>) -> String {
    match last_line {
        Some(line) => format!("{program} exited with code {code}: {line}"),
        None => format!("{program} exited with code {code}"),
    }
}

pub(crate) fn no_url(program: &str, seconds: u64) -> String {
    format!("{program} printed no URL within {seconds} seconds.")
}

pub(crate) fn step_timeout(program: &str, seconds: u64) -> String {
    format!("{program} did not finish setting up the tunnel within {seconds} seconds.")
}

pub(crate) fn poll_failed(program: &str, error: &str) -> String {
    format!("{program} stopped: {error}")
}

pub(crate) const NO_PROJECT: &str = "Open a project to share a port.";
pub(crate) const PROJECT_CLOSED: &str = "The tunnel's project is no longer open.";
pub(crate) const TARGET_PROMPT: &str = "Port or URL to share";
pub const NO_TUNNEL: &str = "That tunnel is no longer running.";
const NO_TUNNELS: &str = "No tunnels are running.";

pub(crate) fn waiting_for(program: &str) -> String {
    format!("Waiting for {program}...")
}

pub(crate) const NOT_FORWARDED: &str = "Not forwarded";

pub(crate) const COPY_URL: &str = "Copy URL";
pub(crate) const OPEN: &str = "Open";
pub(crate) const STOP: &str = "Stop";
pub(crate) const FORWARD_A_PORT: &str = "Forward a Port...";
pub(crate) const SHOW_TUNNELS: &str = "Show Tunnels";

pub(crate) fn tunnel_count(count: usize) -> String {
    match count {
        1 => "1 tunnel".into(),
        n => format!("{n} tunnels"),
    }
}

pub(crate) const COPY_LINK: &str = "Copy Link";
pub(crate) const OPEN_IN_BROWSER: &str = "Open in Browser";
pub(crate) const RETRY: &str = "Retry";
pub(crate) const OPEN_PERMISSIONS: &str = "Open Permissions";
pub(crate) const SIGN_IN: &str = "Sign In to Dev Tunnels";
pub(crate) const OPEN_ADMIN_CONSOLE: &str = "Open Admin Console";
pub const NO_ADMIN_LINK: &str = "That tunnel has no Tailscale admin console link.";

pub(crate) const PROVIDER_PROMPT: &str = "Share with";
pub(crate) const CLOUDFLARE_NOTE: &str = "Public link, new URL each time, no account";
pub(crate) const DEVTUNNELS_NOTE: &str = "Private, organization or public link; needs a Microsoft or GitHub sign-in";
pub(crate) const TAILSCALE_NOTE: &str = "Tailnet or public (Funnel) link; needs Tailscale running";
pub(crate) const TAILNET_LINK_NOTE: &str = "Only people and devices in your tailnet can open it.";
pub(crate) const TAILSCALE_APP_CLI: &str = "On a Mac with the App Store app, use its Install CLI option, or choose /Applications/Tailscale.app/Contents/MacOS/Tailscale for process:tailscale in Settings › Plugins.";
pub(crate) const TAILSCALE_NOT_RUNNING: &str =
    "Tailscale is not running or not signed in. Start Tailscale, sign in, then retry.";

pub(crate) fn enable_funnel(link: &str) -> String {
    format!("Enable Funnel in the Tailscale admin console, then retry: {link}")
}

pub(crate) fn enable_https(link: &str) -> String {
    format!("Enable HTTPS in the Tailscale admin console, then retry: {link}")
}

pub(crate) fn port_in_use(port: u16) -> String {
    format!(
        "HTTPS port {port} is already served by another Tailscale config. Turn it off with `tailscale serve --https={port} off`, or Retry to use another port."
    )
}

pub(crate) fn still_served(port: u16) -> String {
    format!("Tailscale still serves port {port}")
}

/// How to turn off a serve config a stopped tunnel left behind.
pub(crate) fn turn_off_serve(port: u16, funnel: bool) -> String {
    let verb = if funnel { "funnel" } else { "serve" };
    format!("Turn it off with `tailscale {verb} --https={port} off`")
}

pub(crate) fn no_free_port(v: Visibility) -> String {
    match v {
        Visibility::Public => {
            "All HTTPS ports Tailscale Funnel allows (443, 8443, 10000) are in use. Stop a Tailscale tunnel first."
                .into()
        }
        Visibility::Tailnet | Visibility::Private | Visibility::Tenant => {
            "All HTTPS ports for Tailscale tunnels are in use. Stop a Tailscale tunnel first.".into()
        }
    }
}

pub(crate) const VISIBILITY_PROMPT: &str = "Who can open the link";
pub(crate) const PRIVATE: (&str, &str) = ("Private", "Only you, after signing in");
pub(crate) const TENANT: (&str, &str) = ("Tenant", "Your Microsoft Entra organization");
pub(crate) const PUBLIC: (&str, &str) = ("Public", "Anyone with the link");
pub(crate) const TAILNET: (&str, &str) = ("Tailnet", "People and devices in your tailnet");
pub(crate) const KEEP_PROMPT: &str = "Tunnel URL";
pub(crate) const NEW_URL: (&str, &str) = ("New URL each time", "The tunnel is deleted when it stops");
pub(crate) const KEEP_URL: (&str, &str) = ("Keep the same URL", "Reuse this tunnel next time");
pub(crate) const TAILSCALE_NEW_URL: &str = "Use any free HTTPS port";
pub(crate) const TAILSCALE_KEEP_URL: &str = "Reuse the same HTTPS port next time";

pub(crate) const SIGN_IN_PROMPT: &str = "Sign in to Dev Tunnels with";
pub(crate) const MICROSOFT: &str = "Microsoft account or Entra ID";
pub(crate) const GITHUB: &str = "GitHub";
pub const SIGN_IN_BUSY: &str = "Finish signing in to Dev Tunnels in your browser first.";
pub const SIGN_IN_FIRST: &str = "Sign in to Dev Tunnels first: run Forward a Port... and choose Dev Tunnels.";
pub const SIGN_IN_TIMEOUT: &str = "Signing in to Dev Tunnels timed out.";
pub(crate) const SIGN_IN_FAILED: &str = "Couldn't sign in to Dev Tunnels";
pub(crate) const SIGNED_IN: &str = "Signed in to Dev Tunnels";
pub(crate) const TUNNEL_GONE: &str =
    "The tunnel no longer exists (unused tunnels expire after 30 days). Retry creates a new one.";

pub(crate) const CONFIG_WARNING_TITLE: &str = "cloudflared config may override this tunnel";

pub(crate) fn config_warning(path: &str) -> String {
    format!("{path} has ingress rules, which override --url: visitors may get 404s.")
}

pub(crate) fn shared(label: &str) -> String {
    format!("{label} is shared")
}

pub(crate) fn live_body(url: &str, visibility_note: &str, copied: bool) -> String {
    let copied = if copied { "\nLink copied to the clipboard." } else { "" };
    format!("{url}\n{visibility_note}{copied}")
}

pub(crate) fn uses_https(label: &str) -> String {
    format!("{label} uses https")
}

pub(crate) fn restarting_over_https(link_changes: bool) -> &'static str {
    match link_changes {
        true => "Restarting the tunnel over https. Its link changes.",
        false => "Restarting the tunnel over https.",
    }
}

pub(crate) fn share_failed(label: &str) -> String {
    format!("Couldn't share {label}")
}

pub(crate) fn install(program: &str) -> String {
    format!("Install {program}")
}

pub(crate) fn stopped(count: usize) -> String {
    match count {
        0 => NO_TUNNELS.into(),
        1 => "Stopped 1 tunnel.".into(),
        n => format!("Stopped {n} tunnels."),
    }
}

/// Title of the picker of listening ports.
pub(crate) const FORWARD_PICK_TITLE: &str = "Forward a Port";
/// The picker item that asks for a port or URL instead.
pub(crate) const ENTER_TARGET: &str = "Enter a port or URL...";

pub const SETTINGS_CHANGED: &str = "Settings changed. The tunnel restarts to apply them.";

pub(crate) fn visibility_not_offered(provider_name: &str) -> String {
    format!("{provider_name} does not offer that visibility.")
}

pub(crate) const UNKNOWN_PROVIDER: &str = "Choose a tunnel provider.";
pub(crate) const PAGE_VIEW: &str = "The Tunnels window is shown by the plugin's page.";
