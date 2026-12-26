//! npm の版と範囲（<https://github.com/npm/node-semver>）。

use std::cmp::Ordering;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Identifier {
    Number(u64),
    Text(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    core: [u64; 3],
    /// 正式な版なら空。
    pre: Vec<Identifier>,
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.core
            .cmp(&other.core)
            // 正式な版は、同じ数の先行版より新しい。
            .then_with(|| self.pre.is_empty().cmp(&other.pre.is_empty()))
            .then_with(|| self.pre.cmp(&other.pre))
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let partial = Partial::parse(text)?;
        let [Some(major), Some(minor), Some(patch)] = partial.core else {
            return None;
        };
        Some(Self {
            core: [major, minor, patch],
            pre: partial.pre,
        })
    }

    pub fn is_stable(&self) -> bool {
        self.pre.is_empty()
    }
}

/// 一部を省いた版（`1`・`1.2`・`1.x`）。
struct Partial {
    /// 省いたところより後ろは、すべて `None`。
    core: [Option<u64>; 3],
    pre: Vec<Identifier>,
}

impl Partial {
    fn parse(text: &str) -> Option<Self> {
        let text = text.trim().trim_start_matches(['v', '=']).trim_start();
        let text = text.split_once('+').map_or(text, |(version, _)| version);
        let (numbers, pre) = match text.split_once('-') {
            Some((numbers, pre)) => (numbers, Some(pre)),
            None => (text, None),
        };
        let mut core = [None; 3];
        let mut omitted = false;
        for (ix, part) in numbers.split('.').enumerate() {
            let slot = core.get_mut(ix)?;
            if matches!(part, "x" | "X" | "*") || (ix == 0 && text.is_empty()) {
                omitted = true;
            } else {
                let number = number(part)?;
                if !omitted {
                    *slot = Some(number);
                }
            }
        }
        let pre = match pre {
            Some(pre) => pre.split('.').map(identifier).collect::<Option<_>>()?,
            None => Vec::new(),
        };
        Some(Self { core, pre })
    }

    /// 省いたところを 0 にした版。
    fn lowest(&self) -> Version {
        Version {
            core: self.core.map(Option::unwrap_or_default),
            pre: self.pre.clone(),
        }
    }

    /// 省いた範囲を過ぎた、最初の版。どこも省いていないか、すべて省いていれば `None`。
    fn after(&self) -> Option<Version> {
        match self.core {
            [Some(major), None, _] => Some(before_pre([major.saturating_add(1), 0, 0])),
            [Some(major), Some(minor), None] => {
                Some(before_pre([major, minor.saturating_add(1), 0]))
            }
            _ => None,
        }
    }
}

fn number(text: &str) -> Option<u64> {
    (!text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

fn identifier(text: &str) -> Option<Identifier> {
    if let Some(number) = number(text) {
        return Some(Identifier::Number(number));
    }
    let valid = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-';
    (!text.is_empty() && text.bytes().all(valid)).then(|| Identifier::Text(text.to_owned()))
}

/// `core` の、どの先行版よりも前（`1.0.0-0`）。
fn before_pre(core: [u64; 3]) -> Version {
    Version {
        core,
        pre: vec![Identifier::Number(0)],
    }
}

#[derive(Clone, Copy)]
enum Operator {
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
    Equal,
}

struct Comparator {
    operator: Operator,
    version: Version,
}

impl Comparator {
    fn new(operator: Operator, version: Version) -> Self {
        Self { operator, version }
    }

    fn accepts(&self, version: &Version) -> bool {
        match self.operator {
            Operator::Less => *version < self.version,
            Operator::LessOrEqual => *version <= self.version,
            Operator::Greater => *version > self.version,
            Operator::GreaterOrEqual => *version >= self.version,
            Operator::Equal => *version == self.version,
        }
    }
}

/// どれかの組の、すべての条件を満たす版の範囲。
pub struct Range(Vec<Vec<Comparator>>);

impl Range {
    pub fn parse(text: &str) -> Option<Self> {
        text.split("||")
            .map(comparators)
            .collect::<Option<_>>()
            .map(Self)
    }

    /// `version` が範囲に入るか。先行版は、同じ数の先行版を挙げた組にだけ入る。
    pub fn contains(&self, version: &Version) -> bool {
        self.0.iter().any(|set| {
            set.iter().all(|comparator| comparator.accepts(version))
                && (version.is_stable()
                    || set.iter().any(|comparator| {
                        !comparator.version.is_stable() && comparator.version.core == version.core
                    }))
        })
    }

    /// 先行版も、ほかの版と同じように比べる（脆弱性のある範囲に使う）。
    pub fn contains_with_prereleases(&self, version: &Version) -> bool {
        self.0
            .iter()
            .any(|set| set.iter().all(|comparator| comparator.accepts(version)))
    }
}

fn comparators(text: &str) -> Option<Vec<Comparator>> {
    if let Some((from, to)) = text.split_once(" - ") {
        let (from, to) = (Partial::parse(from)?, Partial::parse(to)?);
        let mut set = vec![Comparator::new(Operator::GreaterOrEqual, from.lowest())];
        if let Some(after) = to.after() {
            set.push(Comparator::new(Operator::Less, after));
        } else if to.core[0].is_some() {
            set.push(Comparator::new(Operator::LessOrEqual, to.lowest()));
        }
        return Some(set);
    }
    let mut set = Vec::new();
    let mut rest = text.trim_start();
    while !rest.is_empty() {
        let version = rest.trim_start_matches(['<', '>', '=', '~', '^']);
        let operator = &rest[..rest.len() - version.len()];
        // 記号と版の間には、空白を置ける。
        let version = version.trim_start();
        let end = version.find(char::is_whitespace).unwrap_or(version.len());
        add_comparators(&mut set, operator, &Partial::parse(&version[..end])?)?;
        rest = version[end..].trim_start();
    }
    Some(set)
}

fn add_comparators(set: &mut Vec<Comparator>, operator: &str, partial: &Partial) -> Option<()> {
    use Operator::{Equal, Greater, GreaterOrEqual, Less, LessOrEqual};
    let lowest = partial.lowest();
    let is_any = partial.core[0].is_none();
    let mut add = |operator, version| set.push(Comparator::new(operator, version));
    match operator {
        // 何も除かない。
        "" | "=" | "~" | "~>" | "^" | ">=" | "<=" if is_any => {}
        // どの版も満たさない。
        "<" | ">" if is_any => add(Less, before_pre([0; 3])),
        "" | "=" => match partial.after() {
            Some(after) => {
                add(GreaterOrEqual, lowest);
                add(Less, after);
            }
            None => add(Equal, lowest),
        },
        "~" | "~>" => {
            let [major, minor, _] = lowest.core;
            let end = if partial.core[1].is_some() {
                [major, minor.saturating_add(1), 0]
            } else {
                [major.saturating_add(1), 0, 0]
            };
            add(GreaterOrEqual, lowest);
            add(Less, before_pre(end));
        }
        "^" => {
            let [major, minor, patch] = lowest.core;
            let end = match partial.core {
                [Some(0), Some(0), Some(_)] => [0, 0, patch.saturating_add(1)],
                [Some(0), Some(_), _] => [0, minor.saturating_add(1), 0],
                _ => [major.saturating_add(1), 0, 0],
            };
            add(GreaterOrEqual, lowest);
            add(Less, before_pre(end));
        }
        ">=" => add(GreaterOrEqual, lowest),
        ">" => match partial.after() {
            Some(after) => add(
                GreaterOrEqual,
                Version {
                    pre: Vec::new(),
                    ..after
                },
            ),
            None => add(Greater, lowest),
        },
        "<" => match partial.after() {
            Some(_) => add(Less, before_pre(lowest.core)),
            None => add(Less, lowest),
        },
        "<=" => match partial.after() {
            Some(after) => add(Less, after),
            None => add(LessOrEqual, lowest),
        },
        _ => return None,
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::{Range, Version};

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap_or_else(|| panic!("{text}"))
    }

    fn range(text: &str) -> Range {
        Range::parse(text).unwrap_or_else(|| panic!("{text}"))
    }

    #[test]
    fn versions_are_ordered_as_in_the_specification() {
        // semver.org の 11 の例。
        let ordered = [
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "1.0.0",
            "2.0.0",
            "2.1.0",
            "2.1.1",
        ];
        for pair in ordered.windows(2) {
            assert!(version(pair[0]) < version(pair[1]), "{pair:?}");
        }
        assert_eq!(version("v1.2.3+build.5"), version("1.2.3"));
        for invalid in [
            "", "1", "1.2", "1.2.x", "1.2.3.4", "a.b.c", "1.2.3-", "latest",
        ] {
            assert!(Version::parse(invalid).is_none(), "{invalid}");
        }
    }

    /// node-semver の README の例。
    #[test]
    fn ranges_match_the_examples_of_node_semver() {
        for (text, inside, outside) in [
            (
                ">=1.2.7",
                &["1.2.7", "1.2.8", "2.5.3", "1.3.9"][..],
                &["1.2.6", "1.1.0"][..],
            ),
            (
                ">=1.2.7 <1.3.0",
                &["1.2.7", "1.2.8", "1.2.99"],
                &["1.2.6", "1.3.0", "1.1.0"],
            ),
            (
                "1.2.7 || >=1.2.9 <2.0.0",
                &["1.2.7", "1.2.9", "1.4.6"],
                &["1.2.8", "2.0.0"],
            ),
            (
                ">1.2.3-alpha.3",
                &["1.2.3-alpha.7", "3.4.5"],
                &["3.4.5-alpha.9"],
            ),
            ("1.2.3 - 2.3.4", &["1.2.3", "2.3.4"], &["1.2.2", "2.3.5"]),
            ("1.2 - 2.3.4", &["1.2.0"], &["1.1.9"]),
            ("1.2.3 - 2.3", &["2.3.9"], &["2.4.0", "2.4.0-0"]),
            ("1.2.3 - 2", &["2.9.9"], &["3.0.0", "3.0.0-0"]),
            ("*", &["0.0.0", "9.9.9"], &["1.0.0-alpha"]),
            ("", &["0.0.0"], &["1.0.0-alpha"]),
            ("1.x", &["1.0.0", "1.9.0"], &["0.9.0", "2.0.0", "2.0.0-0"]),
            ("1.2.x", &["1.2.0"], &["1.3.0"]),
            ("1", &["1.5.0"], &["2.0.0"]),
            ("~1.2.3", &["1.2.3", "1.2.9"], &["1.3.0", "1.2.2"]),
            ("~1.2", &["1.2.0"], &["1.3.0"]),
            ("~1", &["1.9.0"], &["2.0.0"]),
            ("~0.2.3", &["0.2.3"], &["0.3.0"]),
            (
                "~1.2.3-beta.2",
                &["1.2.3-beta.4", "1.2.3"],
                &["1.2.4-beta.2", "1.3.0"],
            ),
            (
                "^1.2.3",
                &["1.2.3", "1.9.0"],
                &["2.0.0", "2.0.0-alpha", "1.2.2"],
            ),
            ("^0.2.3", &["0.2.9"], &["0.3.0"]),
            ("^0.0.3", &["0.0.3"], &["0.0.4"]),
            (
                "^1.2.3-beta.2",
                &["1.2.3-beta.4", "1.9.0"],
                &["1.2.4-beta.2"],
            ),
            ("^0.0.3-beta", &["0.0.3-pr.2"], &["0.0.4"]),
            ("^1.2.x", &["1.2.0", "1.9.0"], &["2.0.0"]),
            ("^0.0.x", &["0.0.9"], &["0.1.0"]),
            ("^0.0", &["0.0.9"], &["0.1.0"]),
            ("^1.x", &["1.9.0"], &["2.0.0"]),
            ("^0.x", &["0.9.0"], &["1.0.0"]),
        ] {
            let range = range(text);
            for inside in inside {
                assert!(range.contains(&version(inside)), "{text} に {inside}");
            }
            for outside in outside {
                assert!(!range.contains(&version(outside)), "{text} に {outside}");
            }
        }
    }

    #[test]
    fn partial_versions_after_an_operator_cover_what_they_omit() {
        for (text, inside, outside) in [
            (">1.2", "1.3.0", "1.2.9"),
            ("<=1.2", "1.2.9", "1.3.0"),
            ("<1.2", "1.1.9", "1.2.0"),
            (">=1", "1.0.0", "0.9.9"),
            ("> 1.2.3 <= 1.4", "1.4.9", "1.2.3"),
            ("=1.2.3", "1.2.3", "1.2.4"),
        ] {
            assert!(range(text).contains(&version(inside)), "{text}");
            assert!(!range(text).contains(&version(outside)), "{text}");
        }
        assert!(!range("<*").contains(&version("1.0.0")));
    }

    #[test]
    fn vulnerable_ranges_cover_prereleases() {
        let vulnerable = range(">=4.0.0 <4.17.21");
        assert!(!vulnerable.contains(&version("4.1.0-beta")));
        assert!(vulnerable.contains_with_prereleases(&version("4.1.0-beta")));
        assert!(!vulnerable.contains_with_prereleases(&version("4.17.21")));
    }

    #[test]
    fn what_is_not_a_range_is_refused() {
        for text in [
            "latest",
            "file:../a",
            "git+ssh://x",
            "1.2.3.4",
            "^^1",
            "<>1",
            "1 -",
        ] {
            assert!(Range::parse(text).is_none(), "{text}");
        }
        // 大きすぎる数で溢れない。
        assert!(Range::parse("^18446744073709551615").is_some());
        assert!(Range::parse("^99999999999999999999").is_none());
    }
}
