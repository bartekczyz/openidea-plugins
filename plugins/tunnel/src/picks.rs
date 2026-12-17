//! What forward-port asks after the target: the provider and its options, the last
//! choice of the project first.

use crate::messages;
use crate::provider::{ProviderId, provider};
use crate::supervisor::NewTunnel;
use crate::target::Target;
use crate::timer::root_hash;
use crate::tunnel::Visibility;
use openidea_plugin::{Error, PickItem, host};

const KEEP: &str = "keep";

/// `(key, label, description)` of each choice.
type Choice = (&'static str, &'static str, &'static str);

/// The choices as pick items, the one keyed `last` first.
fn items(choices: &[Choice], last: Option<&str>) -> Vec<PickItem> {
    let mut choices = choices.to_vec();
    choices.sort_by_key(|(key, ..)| Some(*key) != last);
    choices.iter().map(|(key, label, description)| PickItem::new(key, label).description(description)).collect()
}

/// Asks for one of `choices`, the one last chosen (stored under `storage_key`) first, and
/// remembers the answer. Dismissed: `Cancelled`.
fn pick(title: &str, choices: &[Choice], storage_key: &str) -> Result<String, Error> {
    let last = host::storage::get(storage_key).ok().flatten();
    let chosen = host::pick(title, &items(choices, last.as_deref()))?.ok_or(Error::Cancelled)?;
    let _ = host::storage::set(storage_key, &chosen);
    Ok(chosen)
}

fn visibility_choice(v: Visibility) -> Choice {
    let (label, description) = match v {
        Visibility::Private => messages::PRIVATE,
        Visibility::Tenant => messages::TENANT,
        Visibility::Public => messages::PUBLIC,
        Visibility::Tailnet => messages::TAILNET,
    };
    (v.as_str(), label, description)
}

fn provider_choice(id: ProviderId) -> Choice {
    let description = match id {
        ProviderId::Cloudflare => messages::CLOUDFLARE_NOTE,
        ProviderId::DevTunnels => messages::DEVTUNNELS_NOTE,
        ProviderId::Tailscale => messages::TAILSCALE_NOTE,
    };
    (id.as_str(), provider(id).name(), description)
}

/// The provider last used in the project at `root` (shared with the Tunnels window).
pub fn last_provider_key(root: &str) -> String {
    format!("last-provider:{}", root_hash(root))
}

fn visibility_key(id: ProviderId, root: &str) -> String {
    format!("{}-visibility:{}", id.as_str(), root_hash(root))
}

fn keep_key(id: ProviderId, root: &str) -> String {
    format!("{}-keep:{}", id.as_str(), root_hash(root))
}

/// The new-URL and keep-URL choices of provider `id`.
fn keep_choices(id: ProviderId) -> [Choice; 2] {
    let (new, keep) = match id {
        ProviderId::Tailscale => (messages::TAILSCALE_NEW_URL, messages::TAILSCALE_KEEP_URL),
        ProviderId::DevTunnels | ProviderId::Cloudflare => (messages::NEW_URL.1, messages::KEEP_URL.1),
    };
    [("new", messages::NEW_URL.0, new), (KEEP, messages::KEEP_URL.0, keep)]
}

/// Refuses a target the provider can't share.
pub(crate) fn check_target(id: ProviderId, target: &Target) -> Result<(), String> {
    match provider(id).local_only() && !target.is_local() {
        true => Err(messages::LOCAL_ONLY.into()),
        false => Ok(()),
    }
}

/// Asks how to share `target` from the project at `root`.
pub fn new_tunnel(root: &str, target: Target) -> Result<NewTunnel, Error> {
    let choices = ProviderId::all().iter().copied().map(provider_choice).collect::<Vec<_>>();
    let chosen = pick(messages::PROVIDER_PROMPT, &choices, &last_provider_key(root))?;
    let id = ProviderId::parse(&chosen).ok_or(Error::Cancelled)?;
    check_target(id, &target).map_err(Error::Invalid)?;
    let visibility = match provider(id).visibilities() {
        [only] => *only,
        all => {
            let choices: Vec<Choice> = all.iter().copied().map(visibility_choice).collect();
            let chosen = pick(messages::VISIBILITY_PROMPT, &choices, &visibility_key(id, root))?;
            Visibility::parse(&chosen).ok_or(Error::Cancelled)?
        }
    };
    let keep_url =
        provider(id).keeps_url() && pick(messages::KEEP_PROMPT, &keep_choices(id), &keep_key(id, root))? == KEEP;
    Ok(NewTunnel { project: root.into(), target, provider: id, visibility, keep_url, from_window: true })
}

/// How to share `target` with provider `id` without asking: the project's last choices, else
/// the provider's first visibility and a new URL each time. `Err` is why it can't be shared.
pub fn remembered(root: &str, target: Target, id: ProviderId) -> Result<NewTunnel, String> {
    check_target(id, &target)?;
    let stored = |key: String| host::storage::get(&key).ok().flatten();
    let visibilities = provider(id).visibilities();
    let last = stored(visibility_key(id, root)).as_deref().and_then(Visibility::parse);
    let visibility = last.filter(|v| visibilities.contains(v)).unwrap_or(visibilities[0]);
    let keep_url = provider(id).keeps_url() && stored(keep_key(id, root)).as_deref() == Some(KEEP);
    Ok(NewTunnel { project: root.into(), target, provider: id, visibility, keep_url, from_window: true })
}

/// Asks how to sign in to Dev Tunnels: whether with GitHub.
pub fn sign_in_with_github() -> Result<bool, Error> {
    let items = [PickItem::new("microsoft", messages::MICROSOFT), PickItem::new("github", messages::GITHUB)];
    let chosen = host::pick(messages::SIGN_IN_PROMPT, &items)?.ok_or(Error::Cancelled)?;
    Ok(chosen == "github")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(items: &[PickItem]) -> Vec<&str> {
        items.iter().map(|i| i.key.as_str()).collect()
    }

    #[test]
    fn last_choice_comes_first() {
        let choices = [Visibility::Private, Visibility::Tenant, Visibility::Public].map(visibility_choice);
        assert_eq!(keys(&items(&choices, None)), ["private", "tenant", "public"]);
        assert_eq!(keys(&items(&choices, Some("public"))), ["public", "private", "tenant"]);
        assert_eq!(keys(&items(&choices, Some("gone"))), ["private", "tenant", "public"]);
    }

    #[test]
    fn choices_have_labels_and_descriptions() {
        let items = items(&[provider_choice(ProviderId::DevTunnels)], None);
        assert_eq!(
            items[0],
            PickItem::new("devtunnel", "Dev Tunnels")
                .description("Private, organization or public link; needs a Microsoft or GitHub sign-in")
        );
        assert_eq!(visibility_choice(Visibility::Tenant), ("tenant", "Tenant", "Your Microsoft Entra organization"));
        assert_eq!(provider_choice(ProviderId::Cloudflare).1, "Cloudflare");
        assert_eq!(
            provider_choice(ProviderId::Tailscale),
            ("tailscale", "Tailscale", "Tailnet or public (Funnel) link; needs Tailscale running")
        );
        assert_eq!(
            visibility_choice(Visibility::Tailnet),
            ("tailnet", "Tailnet", "People and devices in your tailnet")
        );
    }

    #[test]
    fn keys_are_per_provider() {
        let hash = root_hash("/p");
        assert_eq!(visibility_key(ProviderId::DevTunnels, "/p"), format!("devtunnel-visibility:{hash}"));
        assert_eq!(keep_key(ProviderId::DevTunnels, "/p"), format!("devtunnel-keep:{hash}"));
        assert_eq!(visibility_key(ProviderId::Tailscale, "/p"), format!("tailscale-visibility:{hash}"));
        assert_eq!(keep_key(ProviderId::Tailscale, "/p"), format!("tailscale-keep:{hash}"));
    }

    #[test]
    fn keep_choices_describe_what_is_kept() {
        assert_eq!(
            keep_choices(ProviderId::DevTunnels),
            [
                ("new", "New URL each time", "The tunnel is deleted when it stops"),
                ("keep", "Keep the same URL", "Reuse this tunnel next time"),
            ]
        );
        assert_eq!(
            keep_choices(ProviderId::Tailscale),
            [
                ("new", "New URL each time", "Use any free HTTPS port"),
                ("keep", "Keep the same URL", "Reuse the same HTTPS port next time"),
            ]
        );
    }
}
