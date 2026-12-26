//! Composer の版と制約（<https://getcomposer.org/doc/articles/versions.md>）。

/// `1.x-dev` の `x`。どの数よりも大きい。
const WILDCARD: u64 = 9_999_999;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Stability {
    Dev,
    Alpha,
    Beta,
    Rc,
    Stable,
    Patch,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    parts: [u64; 4],
    stability: Stability,
    /// `beta2` の 2。
    number: Vec<u64>,
}

/// 書いてある版。
struct Written {
    version: Version,
    /// 書いてある数の個数。
    count: usize,
    /// `-beta` などを書いているか。
    has_stability: bool,
}

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        Written::parse(text).map(|written| written.version)
    }

    pub fn is_stable(&self) -> bool {
        self.stability >= Stability::Stable
    }

    /// `parts` の、最も前の版。
    fn first(parts: [u64; 4]) -> Self {
        Self {
            parts,
            stability: Stability::Dev,
            number: Vec::new(),
        }
    }
}

impl Written {
    fn parse(text: &str) -> Option<Self> {
        let lower = text.trim().to_ascii_lowercase();
        let text = lower.strip_prefix('v').unwrap_or(&lower);
        let text = text.split_once('+').map_or(text, |(version, _)| version);
        let mut parts = [0; 4];
        let mut count = 0;
        let mut rest = text;
        let mut branch = false;
        loop {
            let slot = parts.get_mut(count)?;
            if let Some(after) = rest.strip_prefix(['x', '*']).filter(|_| count > 0) {
                parts[count..].fill(WILDCARD);
                (rest, branch) = (after, true);
                break;
            }
            let end = rest
                .find(|ch: char| !ch.is_ascii_digit())
                .unwrap_or(rest.len());
            *slot = rest[..end].parse().ok()?;
            count += 1;
            rest = &rest[end..];
            match rest.strip_prefix('.') {
                Some(after) if after.starts_with(|ch: char| ch.is_ascii_digit() || ch == 'x') => {
                    rest = after;
                }
                _ => break,
            }
        }
        let (stability, number) = stability(rest)?;
        // `1.x` だけでは版にならない（範囲の書き方）。
        if branch && stability != Stability::Dev {
            return None;
        }
        Some(Self {
            version: Version {
                parts,
                stability,
                number,
            },
            count,
            has_stability: !rest.is_empty(),
        })
    }

    /// この版以上。`-beta` などを書いていなければ、同じ数の先行版も含む。
    fn lowest(&self) -> Version {
        if self.has_stability {
            self.version.clone()
        } else {
            Version::first(self.version.parts)
        }
    }

    /// `position` 番目（1 から）の数を 1 つ上げた、最も前の版。
    fn bumped(&self, position: usize) -> Version {
        let mut parts = self.version.parts;
        parts[position - 1] = parts[position - 1].saturating_add(1);
        parts[position..].fill(0);
        Version::first(parts)
    }
}

/// 版の数の後ろ（`-beta2`・`RC1`・`-dev`）。
fn stability(text: &str) -> Option<(Stability, Vec<u64>)> {
    if text.is_empty() {
        return Some((Stability::Stable, Vec::new()));
    }
    let text = text.trim_start_matches(['.', '-', '_']);
    if text.ends_with("dev") {
        return Some((Stability::Dev, Vec::new()));
    }
    let end = text
        .find(|ch: char| !ch.is_ascii_alphabetic())
        .unwrap_or(text.len());
    let stability = match &text[..end] {
        "alpha" | "a" => Stability::Alpha,
        "beta" | "b" => Stability::Beta,
        "rc" => Stability::Rc,
        "stable" => Stability::Stable,
        "patch" | "pl" | "p" => Stability::Patch,
        _ => return None,
    };
    let number = text[end..].trim_start_matches(['.', '-']);
    let number = if number.is_empty() {
        Vec::new()
    } else {
        number
            .split('.')
            .map(|part| part.parse().ok())
            .collect::<Option<_>>()?
    };
    Some((stability, number))
}

enum Condition {
    Less(Version),
    LessOrEqual(Version),
    Greater(Version),
    GreaterOrEqual(Version),
    Equal(Version),
    NotEqual(Version),
    /// `dev-main` のような枝。番号の付いた版は、どれも満たさない。
    Branch,
}

impl Condition {
    fn accepts(&self, version: &Version) -> bool {
        match self {
            Self::Less(limit) => version < limit,
            Self::LessOrEqual(limit) => version <= limit,
            Self::Greater(limit) => version > limit,
            Self::GreaterOrEqual(limit) => version >= limit,
            Self::Equal(limit) => version == limit,
            Self::NotEqual(limit) => version != limit,
            Self::Branch => false,
        }
    }
}

/// どれかの組の、すべての条件を満たす版の範囲。
pub struct Constraint(Vec<Vec<Condition>>);

impl Constraint {
    pub fn parse(text: &str) -> Option<Self> {
        let sets = text
            .split('|')
            .filter(|set| !set.trim().is_empty())
            .map(conditions)
            .collect::<Option<Vec<_>>>()?;
        (!sets.is_empty()).then_some(Self(sets))
    }

    pub fn contains(&self, version: &Version) -> bool {
        self.0
            .iter()
            .any(|set| set.iter().all(|condition| condition.accepts(version)))
    }
}

fn conditions(text: &str) -> Option<Vec<Condition>> {
    // `dev-main as 1.0.x-dev` は、実際に入る左側を見る。
    let text = text.split_once(" as ").map_or(text, |(actual, _)| actual);
    let mut set = Vec::new();
    if let Some((from, to)) = text.split_once(" - ") {
        let (from, to) = (written(from)?, written(to)?);
        set.push(Condition::GreaterOrEqual(from.lowest()));
        set.push(if to.has_stability || to.count >= 3 {
            Condition::LessOrEqual(to.version)
        } else {
            Condition::Less(to.bumped(to.count))
        });
        return Some(set);
    }
    let is_separator = |ch: char| ch == ',' || ch.is_whitespace();
    let mut rest = text.trim_start_matches(is_separator);
    while !rest.is_empty() {
        let version = rest.trim_start_matches(['<', '>', '=', '!', '~', '^']);
        let operator = &rest[..rest.len() - version.len()];
        let version = version.trim_start();
        let end = version.find(is_separator).unwrap_or(version.len());
        add_conditions(&mut set, operator, &version[..end])?;
        rest = version[end..].trim_start_matches(is_separator);
    }
    Some(set)
}

/// `@dev` などの安定度の印と、`#` の後のコミットを除く。
fn without_flags(text: &str) -> &str {
    let text = text.split_once('#').map_or(text, |(version, _)| version);
    text.split_once('@').map_or(text, |(version, _)| version)
}

fn written(text: &str) -> Option<Written> {
    Written::parse(without_flags(text))
}

fn add_conditions(set: &mut Vec<Condition>, operator: &str, text: &str) -> Option<()> {
    let bare = without_flags(text);
    let lower = bare.to_ascii_lowercase();
    if operator.is_empty() {
        if matches!(lower.as_str(), "" | "*" | "x") {
            // `@dev` だけなら、どの版でもよい。
            return (!text.is_empty()).then_some(());
        }
        if lower.starts_with("dev-") {
            set.push(Condition::Branch);
            return Some(());
        }
        let trimmed = lower.trim_end_matches(".*").trim_end_matches(".x");
        if trimmed.len() < lower.len() {
            let written = written(trimmed)?;
            set.push(Condition::GreaterOrEqual(written.lowest()));
            set.push(Condition::Less(written.bumped(written.count)));
            return Some(());
        }
    }
    let written = written(bare)?;
    match operator {
        "" | "=" | "==" => set.push(Condition::Equal(written.version)),
        "!=" | "<>" => set.push(Condition::NotEqual(written.version)),
        ">" => set.push(Condition::Greater(written.version)),
        "<=" => set.push(Condition::LessOrEqual(written.version)),
        ">=" => set.push(Condition::GreaterOrEqual(written.lowest())),
        "<" => set.push(Condition::Less(written.lowest())),
        "~" => {
            set.push(Condition::GreaterOrEqual(written.lowest()));
            let position = written.count.saturating_sub(1).max(1);
            set.push(Condition::Less(written.bumped(position)));
        }
        "^" => {
            set.push(Condition::GreaterOrEqual(written.lowest()));
            let position = match (written.version.parts, written.count) {
                ([0, 0, ..], 3..) => 3,
                ([0, ..], 2..) => 2,
                _ => 1,
            };
            set.push(Condition::Less(written.bumped(position)));
        }
        _ => return None,
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::{Constraint, Version};

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap_or_else(|| panic!("{text}"))
    }

    #[test]
    fn versions_are_ordered_by_number_then_stability() {
        let ordered = [
            "1.0.0-dev",
            "1.0.0-alpha1",
            "1.0.0-beta1",
            "1.0.0-beta2",
            "1.0.0-beta11",
            "1.0.0-RC1",
            "1.0.0",
            "1.0.0-p1",
            "1.0.0.1",
            "1.0.1",
            "1.1",
            "1.10",
            "1.x-dev",
            "2.0",
        ];
        for pair in ordered.windows(2) {
            assert!(version(pair[0]) < version(pair[1]), "{pair:?}");
        }
        assert_eq!(version("v1.2"), version("1.2.0.0"));
        assert_eq!(version("1.0.0RC1"), version("1.0.0-rc.1"));
        assert!(version("1.0.0-p1").is_stable());
        assert!(!version("1.0.0-RC1").is_stable());
        for invalid in ["", "dev-main", "1.x", "1.2.3.4.5", "abc", "1.0-foo"] {
            assert!(Version::parse(invalid).is_none(), "{invalid}");
        }
    }

    /// getcomposer.org の「Versions and constraints」の例。
    #[test]
    fn constraints_match_the_examples_of_the_documentation() {
        for (text, inside, outside) in [
            ("1.0.2", &["1.0.2"][..], &["1.0.3"][..]),
            (">=1.0", &["1.0.0", "1.0.0-beta1", "3.0"], &["0.9.9"]),
            (">=1.0 <2.0", &["1.0", "1.9.9"], &["2.0", "2.0.0-beta1"]),
            (">=1.0,<2.0", &["1.0", "1.9.9"], &["2.0"]),
            (">=1.0 <1.1 || >=1.2", &["1.0.5", "1.2", "5.0"], &["1.1.0"]),
            ("^7.0|^8.0", &["7.4", "8.1"], &["9.0"]),
            ("1.0 - 2.0", &["1.0.0", "2.0.9"], &["2.1.0", "0.9"]),
            ("1.0.0 - 2.1.0", &["2.1.0"], &["2.1.1"]),
            ("1.0.*", &["1.0.0", "1.0.9"], &["1.1.0"]),
            ("1.x", &["1.9"], &["2.0"]),
            ("*", &["0.1", "9.0"], &[]),
            ("~1.2", &["1.2.0", "1.9.9"], &["2.0.0", "1.1.9"]),
            ("~1.2.3", &["1.2.3", "1.2.9"], &["1.3.0"]),
            ("~1", &["1.9"], &["2.0"]),
            (
                "^1.2.3",
                &["1.2.3", "1.9.9"],
                &["2.0.0", "2.0.0-beta1", "1.2.2"],
            ),
            ("^0.3", &["0.3.0", "0.3.9"], &["0.4.0"]),
            ("^0.0.3", &["0.0.3"], &["0.0.4"]),
            ("^0.0", &["0.0.9"], &["0.1.0"]),
            ("^0", &["0.9"], &["1.0"]),
            ("> 1.0 != 1.5.0", &["1.4"], &["1.0", "1.5.0"]),
            ("1.0.0-beta2", &["1.0.0-beta2"], &["1.0.0"]),
            ("^2.0@dev", &["2.1.0"], &["3.0"]),
            ("@dev", &["2.1.0"], &[]),
            ("dev-main as 1.0.x-dev", &[], &["1.0.0"]),
            ("dev-main#abc123 || ^1.0", &["1.1"], &["2.0"]),
        ] {
            let constraint = Constraint::parse(text).unwrap_or_else(|| panic!("{text}"));
            for inside in inside {
                assert!(constraint.contains(&version(inside)), "{text} に {inside}");
            }
            for outside in outside {
                assert!(
                    !constraint.contains(&version(outside)),
                    "{text} に {outside}"
                );
            }
        }
    }

    #[test]
    fn what_is_not_a_constraint_is_refused() {
        for text in ["", " || ", "self.version", "^", "=>1", "foo"] {
            assert!(Constraint::parse(text).is_none(), "{text}");
        }
        assert!(Constraint::parse("^18446744073709551615").is_some());
    }
}
