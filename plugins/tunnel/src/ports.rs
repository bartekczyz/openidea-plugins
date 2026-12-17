//! Listening TCP ports from `lsof -F pcn`, offered as forward-port suggestions.

use crate::messages::ENTER_TARGET;
use crate::target::Target;
use openidea_plugin::PickItem;

/// The `lsof` binary.
pub(crate) const LSOF: &str = "lsof";

/// Listening TCP sockets, no DNS or service names, fields: pid, command, name.
pub(crate) const LSOF_ARGS: [&str; 5] = ["-nP", "-iTCP", "-sTCP:LISTEN", "-F", "pcn"];

/// A port something on this machine listens on, with the owning process name.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct ListeningPort {
    pub port: u16,
    pub process: String,
}

/// Parses `lsof -F pcn` output into ports, deduped (first process wins) and sorted by port.
pub(crate) fn parse_lsof(output: &str) -> Vec<ListeningPort> {
    let mut ports: Vec<ListeningPort> = Vec::new();
    let mut pid = None;
    let mut command = "";
    for line in output.lines() {
        let mut chars = line.trim_end_matches('\r').chars();
        let (Some(id), value) = (chars.next(), chars.as_str()) else {
            continue;
        };
        match id {
            'p' => (pid, command) = (Some(value), ""),
            'c' => command = value,
            'n' => {
                if let (Some(pid), Some(port)) = (pid, parse_port(value)) {
                    add_port(&mut ports, port, process_name(command, pid));
                }
            }
            _ => {}
        }
    }
    ports.sort_by_key(|p| p.port);
    ports
}

/// The command name, or `pid <pid>` when lsof gave none.
fn process_name(command: &str, pid: &str) -> String {
    if command.is_empty() { format!("pid {pid}") } else { command.to_string() }
}

/// Adds the port unless an earlier process already listens on it.
fn add_port(ports: &mut Vec<ListeningPort>, port: u16, process: String) {
    if ports.iter().all(|p| p.port != port) {
        ports.push(ListeningPort { port, process });
    }
}

/// The port after the last `:` of an lsof address (`*:3000`, `[::1]:5173`), if it is 1..=65535.
fn parse_port(name: &str) -> Option<u16> {
    let (_, port) = name.rsplit_once(':')?;
    port.parse().ok().filter(|&p| p != 0)
}

/// Whether a forward target host is this machine.
fn is_local_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || matches!(host, "127.0.0.1" | "::1" | "[::1]" | "0.0.0.0")
}

/// `ports` minus those already forwarded to a local host.
pub(crate) fn suggestions(ports: &[ListeningPort], forwarded: &[&Target]) -> Vec<ListeningPort> {
    let taken = |port: u16| forwarded.iter().any(|t| t.port == port && is_local_host(&t.host));
    ports.iter().filter(|p| !taken(p.port)).cloned().collect()
}

/// Key of the picker item that asks for a port or URL instead of one of the ports.
pub(crate) const ENTER_KEY: &str = "enter";

/// One picker item per port (key: the port, label: the port, description: the process),
/// then the item that asks for a port or URL.
pub(crate) fn port_items(ports: &[ListeningPort]) -> Vec<PickItem> {
    let port = |p: &ListeningPort| {
        let port = p.port.to_string();
        PickItem::new(&port, &port).description(&p.process)
    };
    ports.iter().map(port).chain([PickItem::new(ENTER_KEY, ENTER_TARGET)]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::Scheme;

    const MACOS: &str = include_str!("../tests/fixtures/lsof-macos.txt");
    const LINUX: &str = include_str!("../tests/fixtures/lsof-linux.txt");

    fn lp(port: u16, process: &str) -> ListeningPort {
        ListeningPort { port, process: process.into() }
    }

    fn target(host: &str, port: u16) -> Target {
        Target { scheme: Scheme::Http, host: host.into(), port }
    }

    #[test]
    fn port_items_end_with_the_enter_item() {
        let items = port_items(&[lp(5173, "node"), lp(8080, "java")]);
        let shown: Vec<_> =
            items.iter().map(|i| (i.key.as_str(), i.label.as_str(), i.description.as_deref())).collect();
        assert_eq!(
            shown,
            [("5173", "5173", Some("node")), ("8080", "8080", Some("java")), ("enter", "Enter a port or URL...", None)]
        );
    }

    #[test]
    fn parses_macos_fixture() {
        assert_eq!(
            parse_lsof(MACOS),
            vec![
                lp(5000, "AirPlay Receiver"),
                lp(5173, "node"),
                lp(7000, "AirPlay Receiver"),
                lp(8080, "java"),
                lp(9277, "stable"),
                lp(55185, "rapportd"),
            ]
        );
    }

    #[test]
    fn parses_linux_fixture() {
        assert_eq!(
            parse_lsof(LINUX),
            vec![
                lp(80, "nginx"),
                lp(3000, "node"),
                lp(8000, "python3"),
                lp(8005, "java"),
                lp(8080, "java"),
                lp(37215, "code-insiders"),
            ]
        );
    }

    #[test]
    fn parses_each_address_form() {
        for name in ["*:3000", "127.0.0.1:3000", "[::1]:3000", "[::]:3000", "[fe80::1%lo0]:3000"] {
            assert_eq!(parse_lsof(&format!("p1\ncnode\nf1\nn{name}\n")), vec![lp(3000, "node")], "{name}");
        }
    }

    #[test]
    fn dedupes_keeping_first_process() {
        let out = "p1\ncfirst\nf1\nn*:80\nf2\nn[::]:80\np2\ncsecond\nf1\nn*:80\n";
        assert_eq!(parse_lsof(out), vec![lp(80, "first")]);
    }

    #[test]
    fn empty_output_is_empty() {
        assert!(parse_lsof("").is_empty());
    }

    #[test]
    fn ignores_garbage_and_unknown_fields() {
        let out = "garbage\n\nzzz\np1\ncnode\nuabc\nf1\nTST=LISTEN\nn*:3000\n";
        assert_eq!(parse_lsof(out), vec![lp(3000, "node")]);
    }

    #[test]
    fn skips_names_without_port() {
        assert!(parse_lsof("p1\ncnode\nf1\nn*:*\nf2\nnfoo\n").is_empty());
    }

    #[test]
    fn skips_out_of_range_ports() {
        assert!(parse_lsof("p1\ncnode\nf1\nn*:0\nf2\nn*:70000\n").is_empty());
    }

    #[test]
    fn tolerates_crlf() {
        assert_eq!(parse_lsof("p1\r\ncnode\r\nf1\r\nn*:3000\r\n"), vec![lp(3000, "node")]);
    }

    #[test]
    fn missing_or_empty_command_falls_back_to_pid() {
        assert_eq!(parse_lsof("p123\nf1\nn*:3000\n"), vec![lp(3000, "pid 123")]);
        assert_eq!(parse_lsof("p123\nc\nf1\nn*:3000\n"), vec![lp(3000, "pid 123")]);
    }

    #[test]
    fn skips_name_before_any_process() {
        assert!(parse_lsof("f1\nn*:3000\n").is_empty());
    }

    #[test]
    fn suggestions_drop_ports_forwarded_to_local_hosts() {
        let ports = [lp(1, "a"), lp(2, "b"), lp(3, "c"), lp(4, "d"), lp(5, "e"), lp(6, "f")];
        let owned = [
            target("localhost", 1),
            target("127.0.0.1", 2),
            target("[::1]", 3),
            target("::1", 4),
            target("0.0.0.0", 5),
        ];
        let forwarded: Vec<&Target> = owned.iter().collect();
        assert_eq!(suggestions(&ports, &forwarded), vec![lp(6, "f")]);
    }

    #[test]
    fn suggestions_localhost_is_case_insensitive() {
        let t = target("LocalHost", 1);
        assert!(suggestions(&[lp(1, "a")], &[&t]).is_empty());
    }

    #[test]
    fn suggestions_keep_ports_forwarded_to_other_hosts() {
        let t = target("192.168.1.5", 3000);
        assert_eq!(suggestions(&[lp(3000, "node")], &[&t]), vec![lp(3000, "node")]);
    }
}
