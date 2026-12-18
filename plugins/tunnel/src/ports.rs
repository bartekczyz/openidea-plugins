//! Listening TCP ports from `lsof -F pcn`, offered as forward-port suggestions, ranked by
//! where their process runs (`lsof -d cwd`) and how long it has run (`ps`).

use crate::messages::ENTER_TARGET;
use crate::target::Target;
use openidea_plugin::PickItem;
use std::cmp::Reverse;
use std::collections::HashMap;

/// The `lsof` binary.
pub(crate) const LSOF: &str = "lsof";

/// Listening TCP sockets, no DNS or service names, fields: pid, command, name.
pub(crate) const LSOF_ARGS: [&str; 5] = ["-nP", "-iTCP", "-sTCP:LISTEN", "-F", "pcn"];

/// The `ps` binary.
pub(crate) const PS: &str = "ps";

/// Process names whose ports are never worth forwarding, compared ignoring case: the IDE
/// itself and the Claude agent helper listen on local ports of their own.
const HIDDEN_PROCESSES: [&str; 2] = ["openidea", "claude"];

/// A port something on this machine listens on, with the owning process and where it runs.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListeningPort {
    /// The listening port.
    pub port: u16,
    /// The owning process's name, or `pid <pid>` when lsof gave none.
    pub process: String,
    /// The owning process's id.
    #[serde(skip)]
    pub pid: u32,
    /// The owning process's working directory, when lsof could tell.
    pub folder: Option<String>,
    /// `folder` as shown: project-relative (`web/`, `.`), home-relative (`~/code`), else
    /// absolute; empty when the folder is unknown. Set by [`rank`].
    pub label: String,
    /// Whether `folder` is the project root or inside it. Set by [`rank`].
    pub in_project: bool,
    /// Whether the port is offered only when typed: system daemons and GUI apps (working
    /// directory `/`) and [`HIDDEN_PROCESSES`]. Set by [`rank`].
    pub hidden: bool,
    /// How long the owning process has run, in seconds, when `ps` could tell.
    #[serde(skip)]
    pub elapsed: Option<u64>,
    /// `elapsed` as shown (`2h 5m`), `None` when unknown. Set by [`rank`].
    pub uptime: Option<String>,
}

impl ListeningPort {
    /// A port with no known folder, not yet ranked.
    pub(crate) fn new(port: u16, process: &str, pid: u32) -> Self {
        Self {
            port,
            process: process.to_string(),
            pid,
            folder: None,
            label: String::new(),
            in_project: false,
            hidden: false,
            elapsed: None,
            uptime: None,
        }
    }
}

/// The `(field id, value)` lines of `lsof -F` output, skipping empty lines.
fn fields(output: &str) -> impl Iterator<Item = (char, &str)> {
    output.lines().filter_map(|line| {
        let mut chars = line.trim_end_matches('\r').chars();
        Some((chars.next()?, chars.as_str()))
    })
}

/// Parses `lsof -F pcn` output into ports, deduped (first process wins) and sorted by port.
pub(crate) fn parse_lsof(output: &str) -> Vec<ListeningPort> {
    let mut ports: Vec<ListeningPort> = Vec::new();
    let mut pid = None;
    let mut command = "";
    for (id, value) in fields(output) {
        match id {
            'p' => (pid, command) = (value.parse().ok(), ""),
            'c' => command = value,
            'n' => {
                if let (Some(pid), Some(port)) = (pid, parse_port(value)) {
                    add_port(&mut ports, port, command, pid);
                }
            }
            _ => {}
        }
    }
    ports.sort_by_key(|p| p.port);
    ports
}

/// Adds the port unless an earlier process already listens on it; the process is named
/// `pid <pid>` when lsof gave no command.
fn add_port(ports: &mut Vec<ListeningPort>, port: u16, command: &str, pid: u32) {
    if ports.iter().all(|p| p.port != port) {
        let process = if command.is_empty() { format!("pid {pid}") } else { command.to_string() };
        ports.push(ListeningPort::new(port, &process, pid));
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

/// Arguments of the `lsof` call that prints the working directory of each of `ports`'
/// processes; `None` when there are no ports.
pub(crate) fn cwd_args(ports: &[ListeningPort]) -> Option<Vec<String>> {
    let pids = pid_list(ports)?;
    Some(["-a", "-p", &pids, "-d", "cwd", "-F", "pn"].map(String::from).to_vec())
}

/// Arguments of the `ps` call that prints the elapsed time of each of `ports`' processes;
/// `None` when there are no ports.
pub(crate) fn elapsed_args(ports: &[ListeningPort]) -> Option<Vec<String>> {
    let pids = pid_list(ports)?;
    Some(["-o", "pid=,etime=", "-p", &pids].map(String::from).to_vec())
}

/// The processes' ids, sorted, each once, comma-joined; `None` when there are no ports.
fn pid_list(ports: &[ListeningPort]) -> Option<String> {
    let mut pids: Vec<u32> = ports.iter().map(|p| p.pid).collect();
    pids.sort_unstable();
    pids.dedup();
    if pids.is_empty() {
        return None;
    }
    Some(pids.iter().map(u32::to_string).collect::<Vec<_>>().join(","))
}

/// Seconds in a minute, hour and day.
const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;

/// A number made only of ASCII digits (no sign, no spaces).
fn digits(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// Seconds of a `ps` elapsed time, `[[dd-]hh:]mm:ss`; `None` when malformed (minutes and
/// seconds must be below 60, hours are not range-checked).
fn parse_etime(text: &str) -> Option<u64> {
    let (days, clock) = match text.trim().split_once('-') {
        Some((days, clock)) => (digits(days)?, clock),
        None => (0, text.trim()),
    };
    let parts = clock.split(':').map(digits).collect::<Option<Vec<_>>>()?;
    let (hours, minutes, seconds) = match parts[..] {
        [minutes, seconds] => (0, minutes, seconds),
        [hours, minutes, seconds] => (hours, minutes, seconds),
        _ => return None,
    };
    if minutes >= MINUTE || seconds >= MINUTE {
        return None;
    }
    Some(days * DAY + hours * HOUR + minutes * MINUTE + seconds)
}

/// Parses `ps -o pid=,etime=` output (`<pid> <etime>` per line) into each process's elapsed
/// seconds, skipping lines that do not parse.
pub(crate) fn parse_elapsed(output: &str) -> HashMap<u32, u64> {
    let pair = |line: &str| {
        let mut words = line.split_whitespace();
        let (pid, etime) = (words.next()?, words.next()?);
        words.next().is_none().then_some(())?;
        Some((pid.parse().ok()?, parse_etime(etime)?))
    };
    output.lines().filter_map(pair).collect()
}

/// `seconds` as a compact running time: `<1m`, `5m`, `2h 5m`, `3d 4h`.
fn format_uptime(seconds: u64) -> String {
    let (days, hours, minutes) = (seconds / DAY, seconds % DAY / HOUR, seconds % HOUR / MINUTE);
    match seconds {
        0..MINUTE => "<1m".into(),
        MINUTE..HOUR => format!("{minutes}m"),
        HOUR..DAY => two_units(hours, "h", minutes, "m"),
        _ => two_units(days, "d", hours, "h"),
    }
}

/// `2h 5m`, or just `2h` when the smaller unit is 0.
fn two_units(major: u64, major_unit: &str, minor: u64, minor_unit: &str) -> String {
    if minor == 0 { format!("{major}{major_unit}") } else { format!("{major}{major_unit} {minor}{minor_unit}") }
}

/// Length of a `\xNN` escape.
const LSOF_ESCAPE_LEN: usize = 4;

/// Decodes the `\xNN` escapes (two hex digits, either case) lsof prints for bytes it does not
/// consider printable, such as non-ASCII in the C locale a GUI-launched IDE runs it in, back into
/// text. Anything else (a `\x` without two hex digits, other backslashes) is kept as is, and so is
/// the whole text when the decoded bytes are not valid UTF-8.
fn decode_lsof_escapes(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if let Some(byte) = escaped_byte(&bytes[index..]) {
            decoded.push(byte);
            index += LSOF_ESCAPE_LEN;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).unwrap_or_else(|_| text.to_string())
}

/// The byte of the `\xNN` escape `bytes` starts with, `None` when it does not start with one.
fn escaped_byte(bytes: &[u8]) -> Option<u8> {
    let [b'\\', b'x', high, low, ..] = bytes else {
        return None;
    };
    Some((hex_value(*high)? << 4) | hex_value(*low)?)
}

/// The value of the hex digit `digit`, either case, `None` for any other byte.
fn hex_value(digit: u8) -> Option<u8> {
    char::from(digit).to_digit(16).and_then(|value| u8::try_from(value).ok())
}

/// Parses `lsof -d cwd -F pn` output into each process's working directory (first one wins),
/// with lsof's `\xNN` escapes decoded.
pub(crate) fn parse_cwds(output: &str) -> HashMap<u32, String> {
    let mut cwds = HashMap::new();
    let mut pid = None;
    for (id, value) in fields(output) {
        match id {
            'p' => pid = value.parse().ok(),
            'n' => {
                if let Some(pid) = pid {
                    cwds.entry(pid).or_insert_with(|| decode_lsof_escapes(value));
                }
            }
            _ => {}
        }
    }
    cwds
}

/// `folder` as shown from the project `root` (no trailing `/`): `.` or `web/` inside it,
/// `~` or `~/code` in a home folder, else absolute.
fn folder_label(folder: &str, root: &str) -> String {
    if folder == root {
        return ".".into();
    }
    if let Some(inside) = folder.strip_prefix(root).and_then(|rest| rest.strip_prefix('/')) {
        return format!("{inside}/");
    }
    let home = ["/Users/", "/home/"].iter().find_map(|base| folder.strip_prefix(base));
    match home.map(|user_and_rest| user_and_rest.split_once('/')) {
        Some(Some((_, rest))) => format!("~/{rest}"),
        Some(None) => "~".into(),
        None => folder.into(),
    }
}

/// Sets the port's display fields from its folder and process, the project being at `root`.
fn describe(port: &mut ListeningPort, root: &str) {
    let hidden_process = HIDDEN_PROCESSES.iter().any(|name| port.process.eq_ignore_ascii_case(name));
    let folder = port.folder.as_deref();
    port.label = folder.map_or_else(String::new, |folder| folder_label(folder, root));
    port.in_project = folder.is_some_and(|folder| folder == root || folder.starts_with(&format!("{root}/")));
    port.hidden = hidden_process || folder == Some("/");
    port.uptime = port.elapsed.map(format_uptime);
}

/// `ports` with their display fields set from their folder (relative to the project `root`),
/// in suggestion order, grouped as the page shows them: the project's ports first, then the
/// others; in each group visible before hidden, then newest first (shortest running when `ps`
/// tells, else highest pid: pids mostly grow over time, a heuristic), then by port.
pub(crate) fn rank(mut ports: Vec<ListeningPort>, root: &str) -> Vec<ListeningPort> {
    let root = root.trim_end_matches('/');
    for port in &mut ports {
        describe(port, root);
    }
    ports.sort_by_key(|p| (!p.in_project, p.hidden, p.elapsed.is_none(), p.elapsed, Reverse(p.pid), p.port));
    ports
}

/// Key of the picker item that asks for a port or URL instead of one of the ports.
pub(crate) const ENTER_KEY: &str = "enter";

/// One picker item per port not hidden, in order (key: the port, label: the port,
/// description: the process and its folder), then the item that asks for a port or URL.
pub(crate) fn port_items(ports: &[ListeningPort]) -> Vec<PickItem> {
    let port = |p: &ListeningPort| {
        let port = p.port.to_string();
        let up = p.uptime.as_ref().map(|uptime| format!("up {uptime}"));
        let parts = [Some(p.process.as_str()), Some(p.label.as_str()).filter(|label| !label.is_empty()), up.as_deref()];
        let description = parts.into_iter().flatten().collect::<Vec<_>>().join(" · ");
        PickItem::new(&port, &port).description(&description)
    };
    let visible = ports.iter().filter(|p| !p.hidden);
    visible.map(port).chain([PickItem::new(ENTER_KEY, ENTER_TARGET)]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::Scheme;

    const MACOS: &str = include_str!("../tests/fixtures/lsof-macos.txt");
    const LINUX: &str = include_str!("../tests/fixtures/lsof-linux.txt");
    const MACOS_CWD: &str = include_str!("../tests/fixtures/lsof-cwd-macos.txt");
    const ROOT: &str = "/Users/dev/app";

    fn lp(port: u16, process: &str, pid: u32) -> ListeningPort {
        ListeningPort::new(port, process, pid)
    }

    /// A port whose process runs in `folder`.
    fn in_folder(port: u16, process: &str, pid: u32, folder: &str) -> ListeningPort {
        ListeningPort { folder: Some(folder.into()), ..lp(port, process, pid) }
    }

    /// The single port ranked in `ROOT`.
    fn ranked(port: ListeningPort) -> ListeningPort {
        rank(vec![port], ROOT).remove(0)
    }

    fn label_of(folder: &str) -> String {
        ranked(in_folder(3000, "node", 1, folder)).label
    }

    fn ports_of(ports: &[ListeningPort]) -> Vec<u16> {
        ports.iter().map(|p| p.port).collect()
    }

    fn target(host: &str, port: u16) -> Target {
        Target { scheme: Scheme::Http, host: host.into(), port }
    }

    #[test]
    fn port_items_end_with_the_enter_item() {
        let items = port_items(&[lp(5173, "node", 1), lp(8080, "java", 2)]);
        let shown: Vec<_> =
            items.iter().map(|i| (i.key.as_str(), i.label.as_str(), i.description.as_deref())).collect();
        assert_eq!(
            shown,
            [("5173", "5173", Some("node")), ("8080", "8080", Some("java")), ("enter", "Enter a port or URL...", None)]
        );
    }

    #[test]
    fn port_items_describe_the_folder_and_skip_hidden_ports() {
        let ports = rank(
            vec![in_folder(5173, "node", 3, "/Users/dev/app/web"), in_folder(5000, "AirPlay Receiver", 2, "/")],
            ROOT,
        );
        let items = port_items(&ports);
        let shown: Vec<_> = items.iter().map(|i| (i.key.as_str(), i.description.as_deref())).collect();
        assert_eq!(shown, [("5173", Some("node · web/")), ("enter", None)]);
    }

    #[test]
    fn parses_macos_fixture() {
        assert_eq!(
            parse_lsof(MACOS),
            vec![
                lp(5000, "AirPlay Receiver", 2028),
                lp(5173, "node", 4101),
                lp(7000, "AirPlay Receiver", 2028),
                lp(8080, "java", 5120),
                lp(9277, "stable", 1278),
                lp(55185, "rapportd", 970),
            ]
        );
    }

    #[test]
    fn parses_linux_fixture() {
        assert_eq!(
            parse_lsof(LINUX),
            vec![
                lp(80, "nginx", 812),
                lp(3000, "node", 2210),
                lp(8000, "python3", 2305),
                lp(8005, "java", 3377),
                lp(8080, "java", 3377),
                lp(37215, "code-insiders", 4410),
            ]
        );
    }

    #[test]
    fn parses_each_address_form() {
        for name in ["*:3000", "127.0.0.1:3000", "[::1]:3000", "[::]:3000", "[fe80::1%lo0]:3000"] {
            assert_eq!(parse_lsof(&format!("p1\ncnode\nf1\nn{name}\n")), vec![lp(3000, "node", 1)], "{name}");
        }
    }

    #[test]
    fn dedupes_keeping_first_process() {
        let out = "p1\ncfirst\nf1\nn*:80\nf2\nn[::]:80\np2\ncsecond\nf1\nn*:80\n";
        assert_eq!(parse_lsof(out), vec![lp(80, "first", 1)]);
    }

    #[test]
    fn empty_output_is_empty() {
        assert!(parse_lsof("").is_empty());
    }

    #[test]
    fn ignores_garbage_and_unknown_fields() {
        let out = "garbage\n\nzzz\np1\ncnode\nuabc\nf1\nTST=LISTEN\nn*:3000\n";
        assert_eq!(parse_lsof(out), vec![lp(3000, "node", 1)]);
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
        assert_eq!(parse_lsof("p1\r\ncnode\r\nf1\r\nn*:3000\r\n"), vec![lp(3000, "node", 1)]);
    }

    #[test]
    fn missing_or_empty_command_falls_back_to_pid() {
        assert_eq!(parse_lsof("p123\nf1\nn*:3000\n"), vec![lp(3000, "pid 123", 123)]);
        assert_eq!(parse_lsof("p123\nc\nf1\nn*:3000\n"), vec![lp(3000, "pid 123", 123)]);
    }

    #[test]
    fn skips_name_before_any_process() {
        assert!(parse_lsof("f1\nn*:3000\n").is_empty());
    }

    #[test]
    fn skips_ports_of_a_non_numeric_pid() {
        assert!(parse_lsof("pabc\ncnode\nf1\nn*:3000\n").is_empty());
    }

    #[test]
    fn cwd_args_list_each_pid_once() {
        let ports = [lp(5000, "AirPlay Receiver", 2028), lp(5173, "node", 4101), lp(7000, "AirPlay Receiver", 2028)];
        assert_eq!(cwd_args(&ports).unwrap(), ["-a", "-p", "2028,4101", "-d", "cwd", "-F", "pn"]);
    }

    #[test]
    fn cwd_args_without_ports_is_none() {
        assert_eq!(cwd_args(&[]), None);
    }

    #[test]
    fn parses_cwd_fixture() {
        let cwds = parse_cwds(MACOS_CWD);
        assert_eq!(cwds.len(), 5);
        assert_eq!(cwds[&970], "/");
        assert_eq!(cwds[&4101], "/project/web");
        assert_eq!(cwds[&5120], "/Users/dev/other");
    }

    #[test]
    fn parse_cwds_ignores_garbage_and_pids_without_a_name() {
        let cwds = parse_cwds("garbage\n\np1\nfcwd\np2\nfcwd\nn/srv\npx\nn/nope\nn/orphan\np3\nn/a\nn/b\n");
        assert_eq!(cwds, HashMap::from([(2, "/srv".to_string()), (3, "/a".to_string())]));
    }

    #[test]
    fn parse_cwds_skips_a_name_before_any_process() {
        assert!(parse_cwds("n/srv\n").is_empty());
    }

    #[test]
    fn parse_cwds_tolerates_crlf() {
        assert_eq!(parse_cwds("p7\r\nfcwd\r\nn/srv/app\r\n"), HashMap::from([(7, "/srv/app".to_string())]));
    }

    #[test]
    fn decodes_escaped_non_ascii_bytes() {
        assert_eq!(decode_lsof_escapes(r"/Users/dev/za\xc5\xbc\xc3\xb3\xc5\x82\xc4\x87"), "/Users/dev/zażółć");
    }

    #[test]
    fn decodes_uppercase_and_mixed_case_hex() {
        assert_eq!(decode_lsof_escapes(r"/a\xC5\xBC"), "/aż");
        assert_eq!(decode_lsof_escapes(r"/a\xC5\xbC"), "/aż");
    }

    #[test]
    fn keeps_incomplete_or_non_hex_escapes_as_is() {
        for text in [r"/a\xzz", r"/a\x4", r"/a\x", r"/a\", r"/a\x+f", r"/a\XC5\XBC", r"/a\n", r"/a\\b"] {
            assert_eq!(decode_lsof_escapes(text), text);
        }
    }

    #[test]
    fn keeps_text_whose_decoded_bytes_are_not_utf8() {
        assert_eq!(decode_lsof_escapes(r"/a\xff"), r"/a\xff");
        assert_eq!(decode_lsof_escapes(r"/za\xc5\xbc/b\xc5"), r"/za\xc5\xbc/b\xc5");
    }

    #[test]
    fn leaves_plain_and_already_decoded_paths_unchanged() {
        for text in ["/Users/dev/app", "", "/Users/dev/zażółć"] {
            assert_eq!(decode_lsof_escapes(text), text);
        }
    }

    #[test]
    fn parse_cwds_decodes_escaped_folders() {
        let cwds = parse_cwds("p9\nfcwd\nn/Users/dev/za\\xc5\\xbc\n");
        assert_eq!(cwds, HashMap::from([(9, "/Users/dev/zaż".to_string())]));
    }

    #[test]
    fn a_decoded_folder_inside_a_non_ascii_root_is_in_the_project() {
        let folder = parse_cwds("p9\nfcwd\nn/Users/dev/za\\xc5\\xbc/web\n").remove(&9).unwrap();
        let port = rank(vec![in_folder(3000, "node", 9, &folder)], "/Users/dev/zaż").remove(0);
        assert!(port.in_project);
        assert_eq!(port.label, "web/");
    }

    #[test]
    fn labels_project_folders_relative_to_the_root() {
        assert_eq!(label_of("/Users/dev/app"), ".");
        assert_eq!(label_of("/Users/dev/app/web"), "web/");
        assert_eq!(label_of("/Users/dev/app/packages/api"), "packages/api/");
    }

    #[test]
    fn labels_home_folders_with_a_tilde() {
        assert_eq!(label_of("/Users/dev/app-other"), "~/app-other");
        assert_eq!(label_of("/Users/dev"), "~");
        assert_eq!(label_of("/home/ann/code/site"), "~/code/site");
    }

    #[test]
    fn labels_other_folders_absolute() {
        assert_eq!(label_of("/srv/www"), "/srv/www");
        assert_eq!(label_of("/Users"), "/Users");
        assert_eq!(label_of("/"), "/");
    }

    #[test]
    fn an_unknown_folder_has_no_label_and_is_outside_the_project() {
        let port = ranked(lp(3000, "node", 1));
        assert_eq!(port.label, "");
        assert!(!port.in_project);
        assert!(!port.hidden);
    }

    #[test]
    fn in_project_means_the_root_or_below_it() {
        assert!(ranked(in_folder(1, "a", 1, "/Users/dev/app")).in_project);
        assert!(ranked(in_folder(1, "a", 1, "/Users/dev/app/web")).in_project);
        assert!(!ranked(in_folder(1, "a", 1, "/Users/dev/app-other")).in_project);
        assert!(!ranked(in_folder(1, "a", 1, "/Users/dev")).in_project);
    }

    #[test]
    fn a_root_with_a_trailing_slash_still_matches() {
        let port = rank(vec![in_folder(1, "a", 1, "/Users/dev/app/web")], "/Users/dev/app/").remove(0);
        assert!(port.in_project);
        assert_eq!(port.label, "web/");
    }

    #[test]
    fn processes_running_in_the_filesystem_root_are_hidden() {
        assert!(ranked(in_folder(5000, "AirPlay Receiver", 1, "/")).hidden);
        assert!(!ranked(in_folder(5000, "node", 1, "/srv")).hidden);
    }

    #[test]
    fn the_ide_and_claude_are_hidden_ignoring_case() {
        for process in ["openidea", "OpenIDEA", "claude", "Claude"] {
            assert!(ranked(in_folder(3000, process, 1, ROOT)).hidden, "{process}");
        }
        assert!(!ranked(in_folder(3000, "claude-like", 1, ROOT)).hidden);
    }

    #[test]
    fn ranks_in_project_then_visible_then_newest_then_by_port() {
        let ports = vec![
            in_folder(1, "daemon", 900, "/"),
            in_folder(2, "old-outside", 100, "/srv"),
            in_folder(3, "new-outside", 800, "/srv"),
            in_folder(4, "old-inside", 200, "/Users/dev/app"),
            in_folder(5, "new-inside", 700, "/Users/dev/app/web"),
            in_folder(6, "new-inside-too", 700, "/Users/dev/app/web"),
            lp(7, "unknown", 999),
            in_folder(8, "claude", 1000, "/Users/dev/app"),
        ];
        assert_eq!(ports_of(&rank(ports, ROOT)), [5, 6, 4, 8, 7, 3, 2, 1]);
    }

    /// A port whose process has run for `seconds`.
    fn running(port: u16, pid: u32, seconds: u64) -> ListeningPort {
        ListeningPort { elapsed: Some(seconds), ..lp(port, "node", pid) }
    }

    #[test]
    fn elapsed_ranks_shortest_running_first_over_pid() {
        let ports = vec![running(1, 900, 600), running(2, 100, 5), lp(3, "unknown", 999), running(4, 500, 5)];
        assert_eq!(ports_of(&rank(ports, ROOT)), [4, 2, 1, 3]);
    }

    #[test]
    fn elapsed_args_list_each_pid_once() {
        let ports = [lp(5000, "a", 2028), lp(5173, "node", 4101), lp(7000, "a", 2028)];
        assert_eq!(elapsed_args(&ports).unwrap(), ["-o", "pid=,etime=", "-p", "2028,4101"]);
        assert_eq!(elapsed_args(&[]), None);
    }

    #[test]
    fn parses_etime_forms() {
        assert_eq!(parse_etime("00:00"), Some(0));
        assert_eq!(parse_etime("05:07"), Some(307));
        assert_eq!(parse_etime("01:02:03"), Some(3723));
        assert_eq!(parse_etime("2-03:04:05"), Some(2 * 86400 + 3 * 3600 + 4 * 60 + 5));
        assert_eq!(parse_etime("  05:07 "), Some(307));
        assert_eq!(parse_etime("100:00:00"), Some(360_000));
    }

    #[test]
    fn rejects_malformed_etime() {
        for text in [
            "",
            "garbage",
            "1",
            "1:2:3:4",
            "-01:00",
            "61:00",
            "01:61",
            "1-",
            "-1:00:00",
            "a:bc",
            "+1:00",
            "1-2-3:00:00",
        ] {
            assert_eq!(parse_etime(text), None, "{text:?}");
        }
    }

    #[test]
    fn parses_elapsed_output() {
        let output = "  PID     ELAPSED\r\n    1 01-01:12:21\r\n\r\n90279       00:00\nbad line here\n12 xx\n7\n";
        assert_eq!(parse_elapsed(output), HashMap::from([(1, 90_741), (90_279, 0)]));
        assert!(parse_elapsed("").is_empty());
    }

    #[test]
    fn formats_uptime_compactly() {
        let cases = [
            (0, "<1m"),
            (59, "<1m"),
            (60, "1m"),
            (3599, "59m"),
            (3600, "1h"),
            (3660, "1h 1m"),
            (86_399, "23h 59m"),
            (86_400, "1d"),
            (90_000, "1d 1h"),
        ];
        for (seconds, expected) in cases {
            assert_eq!(format_uptime(seconds), expected, "{seconds}");
        }
    }

    #[test]
    fn describe_sets_the_uptime() {
        assert_eq!(ranked(running(1, 1, 7500)).uptime.as_deref(), Some("2h 5m"));
        assert_eq!(ranked(lp(1, "node", 1)).uptime, None);
    }

    #[test]
    fn port_items_show_the_uptime() {
        let ports = rank(
            vec![
                ListeningPort { elapsed: Some(7500), ..in_folder(5173, "node", 3, "/Users/dev/app/web") },
                ListeningPort { elapsed: Some(30), ..lp(8080, "java", 2) },
            ],
            ROOT,
        );
        let items = port_items(&ports);
        let shown: Vec<_> = items.iter().map(|i| (i.key.as_str(), i.description.as_deref())).collect();
        assert_eq!(shown, [("5173", Some("node · web/ · up 2h 5m")), ("8080", Some("java · up <1m")), ("enter", None)]);
    }

    #[test]
    fn suggestions_drop_ports_forwarded_to_local_hosts() {
        let ports = [lp(1, "a", 1), lp(2, "b", 1), lp(3, "c", 1), lp(4, "d", 1), lp(5, "e", 1), lp(6, "f", 1)];
        let owned = [
            target("localhost", 1),
            target("127.0.0.1", 2),
            target("[::1]", 3),
            target("::1", 4),
            target("0.0.0.0", 5),
        ];
        let forwarded: Vec<&Target> = owned.iter().collect();
        assert_eq!(suggestions(&ports, &forwarded), vec![lp(6, "f", 1)]);
    }

    #[test]
    fn suggestions_keep_the_ranked_order() {
        let ports = [lp(9, "a", 1), lp(3, "b", 1), lp(5, "c", 1)];
        let t = target("localhost", 3);
        assert_eq!(ports_of(&suggestions(&ports, &[&t])), [9, 5]);
    }

    #[test]
    fn suggestions_localhost_is_case_insensitive() {
        let t = target("LocalHost", 1);
        assert!(suggestions(&[lp(1, "a", 1)], &[&t]).is_empty());
    }

    #[test]
    fn suggestions_keep_ports_forwarded_to_other_hosts() {
        let t = target("192.168.1.5", 3000);
        assert_eq!(suggestions(&[lp(3000, "node", 1)], &[&t]), vec![lp(3000, "node", 1)]);
    }
}
