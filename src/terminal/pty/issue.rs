//! Login banner selection and expansion. Only called for a fresh VT login.
use super::{get_uname, trusted_text, UnameInfo};
use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

const LIMIT: usize = 64 * 1024;

fn trusted_dir(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| m.is_dir() && m.uid() == 0 && m.mode() & 0o022 == 0)
}

pub fn read_issue(tty: &str) -> Option<String> {
    let mut banner = Banner::default();
    let mut main = false;
    let mut fragments = BTreeMap::new();
    for root in ["/etc", "/run", "/usr/lib"].map(Path::new) {
        if !trusted_dir(root) {
            continue;
        }
        if !main {
            let file = root.join("issue");
            let local = root == Path::new("/etc");
            if let Some(text) = trusted_text(&file, local) {
                banner.append(&text, tty, local);
                main = true;
            } else if file
                .read_link()
                .is_ok_and(|path| path == Path::new("/dev/null"))
            {
                main = true;
            }
        }
        let dir = root.join("issue.d");
        if !trusted_dir(&dir) {
            continue;
        }
        let Ok(entries) = dir.read_dir() else {
            continue;
        };
        // Resolve duplicate names before opening files. A local /dev/null
        // link masks the vendor entry without following any drop-in links.
        for entry in entries
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|v| v == "issue"))
            .take(128)
        {
            if entry
                .file_type()
                .is_ok_and(|ty| ty.is_file() || ty.is_symlink())
            {
                fragments
                    .entry(entry.file_name())
                    .or_insert_with(|| entry.path());
            }
        }
    }
    for path in fragments.into_values() {
        if banner.full() {
            break;
        }
        if let Some(text) = trusted_text(&path, false) {
            banner.append(&text, tty, false);
        }
    }
    (!banner.output.is_empty()).then_some(banner.output)
}

#[derive(Default)]
struct Banner {
    output: String,
    consumed: usize,
    uname: Option<UnameInfo>,
    domain: Option<String>,
    release: Option<BTreeMap<String, String>>,
}

/// The address for `\4` or `\6`, preferring a global one. Without a name,
/// any interface except loopback qualifies.
fn address(name: Option<&str>, v4: bool) -> Option<std::net::IpAddr> {
    use nix::net::if_::InterfaceFlags as F;
    nix::ifaddrs::getifaddrs().ok()?
        .filter(|i| i.flags.contains(F::IFF_UP)
            && name.map_or(!i.flags.contains(F::IFF_LOOPBACK), |name| i.interface_name == name))
        .filter_map(|i| {
            let a = i.address?;
            if v4 {
                let ip = std::net::Ipv4Addr::from(a.as_sockaddr_in()?.ip());
                Some((ip.is_link_local(), ip.into()))
            } else {
                let ip = a.as_sockaddr_in6()?.ip();
                Some((ip.segments()[0] & 0xffc0 == 0xfe80, ip.into()))
            }
        })
        .min_by_key(|&(link_local, _)| link_local)
        .map(|(_, ip)| ip)
}

/// Lines for `\\a`: the addresses of each interface, global ones if any.
fn interfaces() -> String {
    use nix::net::if_::InterfaceFlags as F;
    let names: std::collections::BTreeSet<String> = nix::ifaddrs::getifaddrs().into_iter().flatten()
        .filter(|i| i.flags.contains(F::IFF_UP) && !i.flags.contains(F::IFF_LOOPBACK))
        .map(|i| i.interface_name).collect();
    names.iter().filter_map(|name| {
        let found: Vec<_> = [true, false].into_iter().filter_map(|v4| address(Some(name), v4)).map(|ip| ip.to_string()).collect();
        (!found.is_empty()).then(|| format!("{name}: {}\r\n", found.join(" ")))
    }).collect()
}

fn release_fields(text: &str) -> BTreeMap<String, String> {
    let mut fields = BTreeMap::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty()
            || !key
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        {
            continue;
        }
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .or_else(|| value.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
            .unwrap_or(value);
        if !value.chars().any(char::is_control) {
            fields.insert(key.to_owned(), value.to_owned());
        }
    }
    fields
}

impl Banner {
    fn full(&self) -> bool {
        self.consumed >= LIMIT || self.output.len() >= LIMIT
    }

    fn append(&mut self, text: &str, tty: &str, local: bool) {
        if self.consumed + text.len() > LIMIT {
            return;
        }
        self.consumed += text.len();
        let out = &mut self.output;
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            if out.len() >= LIMIT {
                break;
            }
            if c != '\\' {
                if !local && c.is_control() && !matches!(c, '\n' | '\r' | '\t') {
                    continue;
                }
                if c == '\n' && !out.ends_with('\r') {
                    out.push('\r');
                }
                out.push(c);
                continue;
            }
            let Some(code) = chars.next() else {
                out.push('\\');
                break;
            };
            match code {
                'd' => out.push_str(&chrono::Local::now().format("%a %b %d %Y").to_string()),
                't' => out.push_str(&chrono::Local::now().format("%H:%M:%S").to_string()),
                'l' => out.push_str(tty),
                'o' => out.push_str(
                    self.domain
                        .get_or_insert_with(|| super::get_domainname().unwrap_or_default()),
                ),
                'S' => {
                    let explicit = chars.as_str().starts_with('{');
                    let key = if explicit {
                        let rest = &chars.as_str()[1..];
                        let Some(end) = rest.bytes().take(64).position(|b| b == b'}') else {
                            out.push_str(r"\S");
                            continue;
                        };
                        chars = rest[end + 1..].chars();
                        &rest[..end]
                    } else {
                        "PRETTY_NAME"
                    };
                    let fields = self.release.get_or_insert_with(|| {
                        let text = trusted_text(Path::new("/etc/os-release"), true)
                            .or_else(|| trusted_text(Path::new("/usr/lib/os-release"), true));
                        release_fields(text.as_deref().unwrap_or_default())
                    });
                    if let Some(value) = fields.get(key) {
                        out.push_str(value);
                    } else if !explicit {
                        out.push_str(&self.uname.get_or_insert_with(get_uname).sysname);
                    }
                }
                'm' => out.push_str(&self.uname.get_or_insert_with(get_uname).machine),
                'n' => out.push_str(&self.uname.get_or_insert_with(get_uname).nodename),
                'r' => out.push_str(&self.uname.get_or_insert_with(get_uname).release),
                's' => out.push_str(&self.uname.get_or_insert_with(get_uname).sysname),
                'v' => out.push_str(&self.uname.get_or_insert_with(get_uname).version),
                '4' | '6' => {
                    let mut name = None;
                    if let Some((arg, rest)) = chars.as_str().strip_prefix('{').and_then(|s| s.split_once('}')) {
                        name = Some(arg);
                        chars = rest.chars();
                    }
                    if let Some(ip) = address(name, code == '4') {
                        out.push_str(&ip.to_string());
                    }
                }
                'a' | 'A' => out.push_str(&interfaces()),
                'e' => {
                    let name = chars.as_str().strip_prefix('{').and_then(|s| s.split_once('}'));
                    if let Some((_, rest)) = name { chars = rest.chars(); }
                    let code = match name.map(|(name, _)| name) {
                        None => "",
                        Some("black") => "[30m",
                        Some("blink") => "[5m",
                        Some("blue") => "[34m",
                        Some("bold") => "[1m",
                        Some("brown") => "[33m",
                        Some("cyan") => "[36m",
                        Some("darkgray") => "[1;30m",
                        Some("gray" | "lightgray") => "[37m",
                        Some("green") => "[32m",
                        Some("halfbright") => "[2m",
                        Some("lightblue") => "[1;34m",
                        Some("lightcyan") => "[1;36m",
                        Some("lightgreen") => "[1;32m",
                        Some("lightmagenta") => "[1;35m",
                        Some("lightred") => "[1;31m",
                        Some("magenta") => "[35m",
                        Some("red") => "[31m",
                        Some("reset") => "[0m",
                        Some("reverse") => "[7m",
                        Some("yellow") => "[1;33m",
                        Some(_) => continue,
                    };
                    // Only the local file may control the terminal.
                    if local { out.push('\x1b'); out.push_str(code); }
                }
                // Like agetty, keep the character after the backslash.
                other if local || !other.is_control() => out.push(other),
                _ => {}
            }
        }
        if out.len() > LIMIT {
            let mut end = LIMIT;
            while !out.is_char_boundary(end) {
                end -= 1;
            }
            out.truncate(end);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_of_stock_banners_are_expanded() {
        let mut banner = Banner::default();
        banner.append("\\e{red}x\\e{reset} \\a|\\u|\\U|\\O|\\b\n", "tty2", false);
        assert!(!banner.output.contains('\\'), "{:?}", banner.output);
    }

    #[test]
    fn address_codes_are_expanded() {
        let mut banner = Banner::default();
        banner.append(r"lo: \4{lo} none: \4{nonexistent0} \6{nonexistent0}|", "tty2", true);
        assert_eq!(banner.output, "lo: 127.0.0.1 none:  |");
        banner.output.clear();
        banner.append(r"\4 \6", "tty2", false);
        assert!(!banner.output.contains('\\'), "{}", banner.output);
    }

    #[test]
    fn distribution_fields_are_literal_and_local_to_one_banner() {
        let mut banner = Banner {
            release: Some(release_fields(
                "ID=old\nID=debian\nPRETTY_NAME='Debian Linux'\nVERSION_ID=13\nBAD=\x1b[2J",
            )),
            ..Default::default()
        };
        banner.append(
            r"\S (\S{ID} \S{VERSION_ID}) \S{BAD}\S{UNKNOWN}",
            "tty2",
            true,
        );
        assert_eq!(banner.output, "Debian Linux (debian 13) ");
        banner.append(r"\S{PRETTY_NAME} \\S \l", "tty2", true);
        assert!(banner.output.ends_with(r"Debian Linux \S tty2"));
    }

    #[test]
    fn fragments_cannot_continue_escapes_or_supply_controls() {
        let mut banner = Banner::default();
        banner.append("a\nb\r\n\\", "tty2", true);
        banner.append("l\x1b[31m", "tty2", false);
        assert_eq!(banner.output, "a\r\nb\r\n\\l[31m");
    }

    #[test]
    fn expansion_stays_within_the_byte_budget_at_a_utf8_boundary() {
        let mut banner = Banner::default();
        banner.append(&"a".repeat(LIMIT - 2), "tty2", false);
        banner.append(r"\l", "日本語", false);
        assert_eq!(banner.output.len(), LIMIT - 2);
    }
}
