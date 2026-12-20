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
                '\\' => out.push('\\'),
                other => {
                    out.push('\\');
                    if local || !other.is_control() {
                        out.push(other);
                    }
                }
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
