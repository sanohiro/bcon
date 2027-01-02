//! Labels for the paths, links, hashes and numbers on screen.

use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::OnceLock;

/// Home row first. One letter suffices for most screens.
const ALPHABET: &[u8] = b"asdfghjklqwertyuiopzxcvbnm";

/// One occurrence on screen
#[derive(Debug, PartialEq)]
pub struct Target {
    pub text: String,
    /// Display row, first column and end column of each visible part
    pub spans: Vec<(usize, usize, usize)>,
}

/// Labelled targets and the part of a label typed so far
pub struct Hints {
    targets: Vec<(Target, String)>,
    /// Labels given out since the picker opened
    used: HashSet<String>,
    typed: String,
}

impl Hints {
    pub fn new(targets: Vec<Target>) -> Option<Self> {
        if targets.is_empty() { return None; }
        let mut hints = Self { targets: Vec::new(), used: HashSet::new(), typed: String::new() };
        hints.assign(targets);
        Some(hints)
    }

    /// Short labels go to the newest lines. Equal texts share a label, and a
    /// text keeps its label unless a single letter must become a prefix.
    fn assign(&mut self, targets: Vec<Target>) {
        let old: HashMap<_, _> = self.targets.iter()
            .map(|(target, label)| (target.text.as_str(), label.as_str())).collect();
        let mut chosen = HashMap::new();
        let mut fresh = Vec::new();
        let mut singles = [None; 128];
        let mut prefixes = [false; 128];
        let mut taken = HashSet::new();
        for target in targets.iter().rev() {
            let text = target.text.as_str();
            if chosen.contains_key(text) { continue; }
            let label = old.get(text).copied().unwrap_or_default();
            if label.is_empty() {
                fresh.push(text);
            } else {
                let first = label.as_bytes()[0] as usize;
                if label.len() == 1 { singles[first] = Some(text); }
                prefixes[first] = true;
                taken.insert(label);
            }
            chosen.insert(text.to_owned(), label.to_owned());
        }
        // Each retained single blocks a whole branch of two-letter labels.
        // Split only as many as necessary when more targets appear.
        let n = ALPHABET.len();
        let mut capacity = n * n - singles.iter().flatten().count() * (n - 1);
        for &first in ALPHABET.iter().rev() {
            if capacity >= chosen.len() { break; }
            if let Some(text) = singles[first as usize].take() {
                fresh.insert(0, text);
                capacity += n - 1;
            }
        }
        if !fresh.is_empty() {
            let free = |count| labels(count).into_iter().filter(|label| {
                let first = label.as_bytes()[0] as usize;
                if label.len() == 1 { !prefixes[first] }
                else { singles[first].is_none() && !taken.contains(label.as_str()) }
            }).collect::<Vec<_>>();
            let mut labels = free(chosen.len() + self.used.len());
            if labels.len() < fresh.len() { labels = free(usize::MAX); }
            // Prefer labels the user could not already have started typing.
            labels.sort_by_key(|label| self.used.contains(label));
            for (text, label) in fresh.into_iter().zip(labels) {
                self.used.insert(label.clone());
                *chosen.get_mut(text).unwrap() = label;
            }
        }
        self.targets = targets.into_iter().map(|target| {
            let label = chosen[&target.text].clone();
            (target, label)
        }).filter(|(_, label)| !label.is_empty()).collect();
    }

    /// Follow output that arrives while the labels are shown. Returns
    /// whether any target is left.
    pub fn refresh(&mut self, targets: Vec<Target>) -> bool {
        if !self.targets.iter().map(|(target, _)| target).eq(targets.iter()) {
            self.assign(targets);
            if self.visible().next().is_none() { self.typed.clear(); }
        }
        !self.targets.is_empty()
    }

    /// Targets that the typed letters can still reach
    pub fn visible(&self) -> impl Iterator<Item = (&Target, &str)> {
        self.targets.iter().filter(|(_, label)| label.starts_with(&self.typed))
            .map(|(target, label)| (target, label.as_str()))
    }

    pub fn typed(&self) -> usize { self.typed.len() }

    pub fn erase(&mut self) { self.typed.pop(); }

    /// Add a letter. Returns the text once its label is complete. Letters
    /// that lead nowhere are ignored.
    pub fn press(&mut self, letter: char) -> Option<&str> {
        self.typed.push(letter);
        if self.visible().next().is_none() { self.typed.pop(); }
        self.targets.iter().find(|(_, label)| *label == self.typed).map(|(target, _)| target.text.as_str())
    }
}

/// Labels of one letter, and of two starting with the last letters when
/// one is not enough. No label is the beginning of another.
fn labels(count: usize) -> Vec<String> {
    let n = ALPHABET.len();
    let count = count.min(n * n);
    let prefixes = (0..n).find(|k| n - k + n * k >= count).unwrap_or(n);
    let (single, double) = ALPHABET.split_at(n - prefixes);
    single.iter().map(|&a| char::from(a).to_string())
        .chain(double.iter().rev().flat_map(|&a| ALPHABET.iter().map(move |&b| String::from_utf8(vec![a, b]).unwrap())))
        .take(count).collect()
}

fn pattern() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        // Word boundaries are ASCII: Japanese runs on without spaces.
        // A path component may start with other letters, but ASCII ones
        // end where such text follows them.
        let alternatives = [
            r"(?:git|ssh|git\+ssh)://[A-Za-z0-9_.@:/~%+=-]+",
            r"(?:---|\+\+\+) [ab]/(?P<diff>\S+)",
            r"(?-u:\b)\d{1,3}(?:\.\d{1,3}){3}(?:[:/]\d+)?(?-u:\b)",
            r"(?-u:\b)[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}(?-u:\b)",
            r"sha256:[0-9a-f]{64}",
            r"[A-Za-z0-9_][A-Za-z0-9_.+-]*@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+(?::[A-Za-z0-9_./~-]+)?",
            concat!(r"(?P<path>(?:[$A-Za-z0-9_.@~][A-Za-z0-9_.@~-]*)?",
                r"(?:/+(?:[A-Za-z0-9_.@%+=#~-]+|[[\p{L}\p{N}]&&[^\x00-\x7F]][\p{L}\p{M}\p{N}_.@%+=#~-]*))+/?)"),
            r"(?P<file>(?:[A-Za-z0-9_][A-Za-z0-9_.+-]*\.[A-Za-z][A-Za-z0-9]{0,6}|\.[A-Za-z][A-Za-z0-9_.-]{2,}))",
            r"(?-u:\b)0x[0-9a-fA-F]{2,}(?-u:\b)",
            r"#[0-9a-fA-F]{6}(?-u:\b)",
            r"(?P<hash>(?-u:\b)[0-9a-f]{7,64}(?-u:\b))",
            r"(?P<number>(?-u:\b)\d{4,}(?-u:\b))",
        ];
        Regex::new(&alternatives.join("|")).expect("hint patterns")
    })
}

/// Length of a path without the Japanese sentence that follows its
/// extension, as in メモ.txtを見る.
fn path_end(path: &str) -> usize {
    let name = path.trim_end_matches('/').rfind('/').map_or(0, |slash| slash + 1);
    for (dot, _) in path[name..].match_indices('.') {
        let extension = &path[name + dot + 1..];
        let len = extension.bytes().take_while(u8::is_ascii_alphanumeric).count();
        if (1..=7).contains(&len) && extension[len..].starts_with(|c: char| !c.is_ascii()) {
            return name + dot + 1 + len;
        }
    }
    path.len()
}

/// Ranges of `line` worth a label. `urls` were found before and win.
pub fn ranges(line: &str, mut urls: Vec<Range<usize>>) -> Vec<Range<usize>> {
    let found = urls.len();
    for captures in pattern().captures_iter(line) {
        let whole = captures.get(0).unwrap();
        let mut range = captures.name("diff").unwrap_or(whole).range();
        // A full stop after a path ends the sentence. Keep "../..".
        while line[range.clone()].strip_suffix('.').is_some_and(|rest| rest.ends_with(|c: char| c.is_alphanumeric())) {
            range.end -= 1;
        }
        if captures.name("path").is_some() { range.end = range.start + path_end(&line[range.clone()]); }
        let text = &line[range.clone()];
        let before = line[..range.start].chars().next_back();
        let after = line[range.end..].chars().next();
        let keep = if captures.name("path").is_some() {
            // Comments, fractions and closing tags are not paths.
            !text.starts_with("//") && text.contains(char::is_alphabetic) && before != Some('<')
        } else if captures.name("file").is_some() {
            // Names stand alone, unlike fields and methods in source code.
            before.is_none_or(|c| c.is_whitespace() || "\"'`([".contains(c))
                && after.is_none_or(|c| c.is_whitespace() || "\"'`:".contains(c))
        } else if captures.name("hash").is_some() {
            text.contains(|c: char| c.is_ascii_digit())
        } else if captures.name("number").is_some() {
            // The line number after a file name is part of that place.
            before != Some(':') || urls.last().is_none_or(|last| last.end + 1 != range.start)
        } else {
            true
        };
        if keep && !urls[..found].iter().any(|url| url.start < range.end && range.start < url.end) {
            urls.push(range);
        }
    }
    urls.sort_by_key(|range| range.start);
    urls
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_people_copy_from_a_terminal() {
        for (line, expected) in [
            ("  modified:   src/main.rs", &["src/main.rs"][..]),
            ("src/main.rs:42:9: error in Cargo.toml.", &["src/main.rs"]),
            ("-rw-r--r-- 1 me 12345 Cargo.toml .gitignore", &["12345", "Cargo.toml", ".gitignore"]),
            ("see ~/.config/bcon/config.toml, /etc/hosts.", &["~/.config/bcon/config.toml", "/etc/hosts"]),
            ("設定は~/.config/bcon/config.tomlを参照", &["~/.config/bcon/config.toml"]),
            ("詳細は/tmp/fooを見る。コミット1a2b3c4を参照", &["/tmp/foo", "1a2b3c4"]),
            ("/home/me/ドキュメント/メモ.txt", &["/home/me/ドキュメント/メモ.txt"]),
            ("ログは/var/log/メモ.txtにある", &["/var/log/メモ.txt"]),
            ("src/main.rs:4305:73 pid:4821", &["src/main.rs", "4821"]),
            ("cd ../.. && ls ./a", &["./a"]),
            ("commit 038a6d7f01 (origin/2.x)", &["038a6d7f01", "origin/2.x"]),
            ("--- a/src/lib.rs", &["src/lib.rs"]),
            ("git@github.com:sano/bcon.git me@example.com", &["git@github.com:sano/bcon.git", "me@example.com"]),
            ("listen 127.0.0.1:8080 10.0.0.0/8", &["127.0.0.1:8080", "10.0.0.0/8"]),
            ("id 123e4567-e89b-12d3-a456-426614174000 0xdeadbeef #ff8800", &["123e4567-e89b-12d3-a456-426614174000", "0xdeadbeef", "#ff8800"]),
            // Nothing useful in source code, markup, prose and progress.
            ("let x = self.name; foo.bar(1); // note //note </div> 3/10 e.g. defaced 12:34", &[]),
        ] {
            let found: Vec<_> = ranges(line, Vec::new()).into_iter().map(|range| &line[range]).collect();
            assert_eq!(found, expected, "{line}");
        }
        let line = "x https://a.b/c/d.rs y/z";
        let found: Vec<_> = ranges(line, vec![2..20]).into_iter().map(|range| &line[range]).collect();
        assert_eq!(found, ["https://a.b/c/d.rs", "y/z"]);
    }

    #[test]
    fn labels_are_short_unique_and_never_prefixes() {
        for count in [0, 1, 26, 27, 52, 300, 676, 1000] {
            let labels = labels(count);
            assert_eq!(labels.len(), count.min(676));
            for (i, a) in labels.iter().enumerate() {
                assert!(labels.iter().enumerate().all(|(j, b)| i == j || !b.starts_with(a.as_str())), "{a}");
            }
        }
        assert_eq!(labels(27)[24..], ["n", "ma", "ms"]);
    }

    #[test]
    fn typing_a_label_returns_its_text() {
        let target = |text: &str, row| Target { text: text.into(), spans: vec![(row, 0, 1)] };
        let mut hints = Hints::new(vec![target("one", 0), target("two", 1), target("one", 2)]).unwrap();
        // The same text has the same label, and the last row comes first.
        assert_eq!(hints.visible().map(|(_, label)| label).collect::<Vec<_>>(), ["a", "s", "a"]);
        assert_eq!(hints.press('z'), None);
        assert_eq!(hints.press('s'), Some("two"));

        let all = |n: usize| (0..n).map(|i| target(&i.to_string(), i)).collect::<Vec<_>>();
        let mut hints = Hints::new(all(30)).unwrap();
        let (text, label) = hints.visible().next().map(|(t, l)| (t.text.clone(), l.to_string())).unwrap();
        assert_eq!(label.len(), 2);
        let letters: Vec<_> = label.chars().collect();
        assert_eq!(hints.press(letters[0]), None);
        assert!(hints.typed() == 1 && hints.visible().count() < 30);
        hints.refresh(all(30));
        assert_eq!(hints.typed(), 1);
        assert_eq!(hints.press(letters[1]), Some(text.as_str()));
        hints.erase();
        // Only labels of one letter are left, so the typed one leads nowhere.
        assert!(hints.refresh(all(30).split_off(20)));
        assert!(hints.typed() == 0 && hints.visible().count() == 10);
        assert!(!hints.refresh(Vec::new()));
        assert!(Hints::new(Vec::new()).is_none());
    }

    #[test]
    fn growing_screen_can_split_a_single_letter_label() {
        let screen = |count| (0..count).map(|i| Target { text: i.to_string(), spans: vec![(i, 0, 1)] }).collect();
        let mut hints = Hints::new(screen(26)).unwrap();
        for count in [27, 52, 300, 676] {
            assert!(hints.refresh(screen(count)));
            let labels: Vec<_> = hints.visible().map(|(_, label)| label).collect();
            assert_eq!(labels.len(), count);
            for (i, label) in labels.iter().enumerate() {
                assert!(labels.iter().enumerate().all(|(j, other)| i == j || !other.starts_with(label)));
            }
        }
    }

    #[test]
    fn labels_stay_with_their_text_while_output_arrives() {
        let screen = |range: Range<usize>| range.clone()
            .map(|i| Target { text: i.to_string(), spans: vec![(i - range.start, 0, 1)] }).collect::<Vec<_>>();
        let labels = |hints: &Hints| hints.visible().map(|(t, l)| (t.text.clone(), l.to_string())).collect::<HashMap<_, _>>();
        let mut hints = Hints::new(screen(0..20)).unwrap();
        for top in 1..100 {
            let before = labels(&hints);
            assert!(hints.refresh(screen(top..top + 20)));
            let after = labels(&hints);
            assert_eq!(after.len(), 20);
            for (text, label) in &after {
                assert!(before.get(text).is_none_or(|old| old == label), "{text}: {label}");
                assert!(after.iter().all(|(other, l)| other == text || !l.starts_with(label.as_str())), "{label}");
            }
            // The label of the line that left is not handed on at once.
            let gone = &before[&(top - 1).to_string()];
            assert!(!after.values().any(|label| label == gone), "{gone}");
        }
    }
}
