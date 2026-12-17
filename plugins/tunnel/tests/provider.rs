//! The provider registry through the crate boundary.

use tunnel::cloudflare::{CONFIG_DIRS, CONFIG_FILES, has_ingress_rules};
use tunnel::provider::{ProviderId, Stream, provider};
use tunnel::target::parse;

#[test]
fn cloudflare_through_the_registry() {
    let id = ProviderId::parse("cloudflare").unwrap();
    let p = provider(id);
    assert_eq!(p.id().as_str(), "cloudflare");
    assert_eq!(p.name(), "Cloudflare");
    assert_eq!(p.program(), "cloudflared");
    assert!(p.install_url().starts_with("https://"));
    assert_eq!(p.url_stream(), Stream::Stderr);
    assert_eq!(p.visibility_note(), "Anyone with this link can open it.");
    let c = p.command(&parse("5173").unwrap());
    assert_eq!((c.program.as_str(), c.args.len()), ("cloudflared", 4));
    let line = "INF |  https://abc.trycloudflare.com  |";
    assert_eq!(p.parse_url(line).as_deref(), Some("https://abc.trycloudflare.com"));
}

#[test]
fn cloudflare_config_detection() {
    assert_eq!(CONFIG_DIRS.len(), 5);
    assert_eq!(CONFIG_FILES.len(), 2);
    assert!(has_ingress_rules("ingress:\n  - service: x\n"));
    assert!(!has_ingress_rules("# ingress:\n"));
}

#[test]
fn another_provider_can_implement_the_trait() {
    use openidea_plugin::host::Command;
    use tunnel::provider::Provider;
    use tunnel::target::Target;

    struct Other;
    impl Provider for Other {
        fn id(&self) -> ProviderId {
            ProviderId::Cloudflare
        }
        fn name(&self) -> &'static str {
            "Other"
        }
        fn program(&self) -> &'static str {
            "other"
        }
        fn install_url(&self) -> &'static str {
            "https://example.com"
        }
        fn command(&self, _: &Target) -> Command {
            Command::new("other")
        }
        fn url_stream(&self) -> Stream {
            Stream::Stdout
        }
        fn parse_url(&self, line: &str) -> Option<String> {
            line.strip_prefix("URL ").map(str::to_owned)
        }
    }
    let boxed: Box<dyn Provider> = Box::new(Other);
    assert_eq!(boxed.url_stream(), Stream::Stdout);
    assert_eq!(boxed.parse_url("URL https://x").as_deref(), Some("https://x"));
    assert_eq!(boxed.visibility_note(), "Anyone with this link can open it.");
}
