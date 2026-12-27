//! 標準ライブラリの名前を使うのに要る `import`・`using` を足す。

use std::cmp::Ordering;

use lsp_types::{Position, Range, TextEdit};

use super::{LibraryKind, LibraryName, csharp, java, kotlin};
use crate::assist::AssistLanguage;
use crate::assist::outline::{DeclarationKind, Import, Outline};

/// `name` を使うのに要る `import`・`using` を足す編集。すでに使えるか、別のものを指す
/// （`is_shadowed`）なら `None`。位置はエディタの単位（列は文字で数える）。
pub fn import_edit(
    language: AssistLanguage,
    source: &str,
    outline: &Outline,
    name: &LibraryName,
) -> Option<TextEdit> {
    if is_shadowed(language, source, outline, name) || is_available(language, source, outline, name)
    {
        return None;
    }
    let path = match language {
        AssistLanguage::CSharp => name.package.to_owned(),
        AssistLanguage::Java | AssistLanguage::Kotlin => format!("{}.{}", name.package, name.name),
    };
    let statement = match language {
        AssistLanguage::Java => format!("import {path};"),
        AssistLanguage::Kotlin => format!("import {path}"),
        AssistLanguage::CSharp => format!("using {path};"),
    };
    let (offset, new_text) = match place(language, source, outline, &path) {
        Some(Place::Before(import)) => before(source, import, &statement),
        Some(Place::After(import)) => after(source, import, &statement)?,
        None => first(source, outline.import_position, &statement)?,
    };
    let position = position_at(source, offset)?;
    Some(TextEdit {
        range: Range::new(position, position),
        new_text,
    })
}

/// このファイルでは `name` の名前が、ファイルの中の型か、`import` した別のものを指すか。
/// `import` を足すと食い違うので、標準ライブラリの候補として出さない。
pub fn is_shadowed(
    language: AssistLanguage,
    source: &str,
    outline: &Outline,
    name: &LibraryName,
) -> bool {
    let declared = name.kind == LibraryKind::Type
        && outline
            .declarations
            .iter()
            .any(|it| it.kind == DeclarationKind::Type && it.name == name.name);
    declared
        || outline.imports.iter().any(|import| {
            let imported = match form(source, import) {
                Form::Plain if language == AssistLanguage::CSharp => None,
                Form::Plain => import.path.rsplit('.').next(),
                Form::Alias(alias) => Some(alias),
                Form::Global | Form::Other => None,
            };
            imported == Some(name.name) && !is_full_name(&import.path, name)
        })
}

/// `import` を足さなくても、`name` をそのままの名前で使えるか。
fn is_available(
    language: AssistLanguage,
    source: &str,
    outline: &Outline,
    name: &LibraryName,
) -> bool {
    let imported = outline
        .imports
        .iter()
        .any(|import| match form(source, import) {
            Form::Plain | Form::Global => match language {
                AssistLanguage::CSharp => import.path == name.package,
                AssistLanguage::Java | AssistLanguage::Kotlin => {
                    is_full_name(&import.path, name)
                        || import.path.strip_suffix(".*") == Some(name.package)
                }
            },
            Form::Alias(alias) => alias == name.name && is_full_name(&import.path, name),
            Form::Other => false,
        });
    let package = outline.package.as_deref();
    imported
        || match language {
            AssistLanguage::Java => {
                java::IMPLICIT.contains(&name.package) || package == Some(name.package)
            }
            AssistLanguage::Kotlin => {
                kotlin::IMPLICIT.contains(&name.package) || package == Some(name.package)
            }
            AssistLanguage::CSharp => {
                // 外側の名前空間のものも、そのまま使える。
                let enclosed = package.is_some_and(|package| {
                    package
                        .strip_prefix(name.package)
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
                });
                enclosed
                    || csharp::IMPLICIT.contains(&name.package)
                        && !writes_implicit_usings(source, outline)
            }
        }
}

/// 暗黙の `using` に入っている名前空間を、自分で書いているか（書いていなければ、暗黙の `using` を使う
/// プロジェクトとみなす）。
fn writes_implicit_usings(source: &str, outline: &Outline) -> bool {
    outline.imports.iter().any(|import| {
        csharp::IMPLICIT.contains(&import.path.as_str())
            && matches!(form(source, import), Form::Plain | Form::Global)
    })
}

fn is_full_name(path: &str, name: &LibraryName) -> bool {
    path.strip_suffix(name.name)
        .and_then(|rest| rest.strip_suffix('.'))
        == Some(name.package)
}

/// `import` の書き方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form<'a> {
    Plain,
    /// `import a.B as C`・`using C = a.B;` の `C`。
    Alias(&'a str),
    /// `global using`。ほかの `using` より前に書く決まり。
    Global,
    /// `import static`・`using static`・`import module`。
    Other,
}

fn form<'a>(source: &'a str, import: &Import) -> Form<'a> {
    let text = source.get(import.range.clone()).unwrap_or_default();
    let mut words = text.split_whitespace();
    let global = words.clone().next() == Some("global");
    if global {
        words.next();
    }
    if matches!(words.nth(1), Some("static" | "module")) {
        return Form::Other;
    }
    if let Some((left, _)) = text.split_once('=')
        && !text.starts_with("import")
    {
        return left
            .split_whitespace()
            .next_back()
            .map_or(Form::Other, Form::Alias);
    }
    let mut words = text.split_whitespace().skip(2);
    if words.next() == Some("as") {
        return words.next().map_or(Form::Other, |alias| {
            Form::Alias(alias.trim_end_matches(';').trim_matches('`'))
        });
    }
    if global { Form::Global } else { Form::Plain }
}

/// 新しい `import` を、どの `import` の隣に入れるか。
enum Place<'a> {
    Before(&'a Import),
    After(&'a Import),
}

/// `import` が 1 つもなければ `None`。
fn place<'a>(
    language: AssistLanguage,
    source: &str,
    outline: &'a Outline,
    path: &str,
) -> Option<Place<'a>> {
    let unconditional = unconditional_imports(language, source, &outline.imports);
    let plain: Vec<&Import> = unconditional
        .iter()
        .copied()
        .filter(|import| form(source, import) == Form::Plain)
        .collect();
    if let Some(place) = orders(language)
        .iter()
        .find_map(|order| place_in_order(&plain, path, *order))
    {
        return Some(place);
    }
    // 全体の並びは決まっていない。最初の語が同じもの（`java` など）の中で、同じように探す。
    let root = |path: &str| path.split('.').next().map(str::to_owned);
    let related: Vec<&Import> = plain
        .iter()
        .copied()
        .filter(|import| root(&import.path) == root(path))
        .collect();
    [false, true]
        .into_iter()
        .find_map(|ignores_case| place_in_order(&related, path, Order(&["*"], ignores_case)))
        .or_else(|| {
            related
                .last()
                .or(plain.last())
                .or(unconditional.last())
                .map(|import| Place::After(import))
        })
}

/// `#if` の中にない `import`。中のものの隣に入れると、条件の付いた `import` になる。
fn unconditional_imports<'a>(
    language: AssistLanguage,
    source: &str,
    imports: &'a [Import],
) -> Vec<&'a Import> {
    let head = imports
        .last()
        .and_then(|last| source.get(..last.range.start))
        .unwrap_or_default();
    if language != AssistLanguage::CSharp || !head.contains('#') {
        return imports.iter().collect();
    }
    let mut depth = 0_usize;
    let mut line_start = 0;
    let mut lines = head.split_inclusive('\n').peekable();
    imports
        .iter()
        .filter(|import| {
            while let Some(line) = lines.next_if(|_| line_start < import.range.start) {
                line_start += line.len();
                let directive = line
                    .trim_start()
                    .strip_prefix('#')
                    .map_or("", str::trim_start);
                if directive.starts_with("if") {
                    depth += 1;
                } else if directive.starts_with("endif") {
                    depth = depth.saturating_sub(1);
                }
            }
            depth == 0
        })
        .collect()
}

/// `import` の並べ方。最初の語による組の順（`*` はほかのすべて）と、組の中で大文字と小文字を区別しないか。
#[derive(Clone, Copy)]
struct Order(&'static [&'static str], bool);

/// よくある並べ方。前のものほど優先する。
fn orders(language: AssistLanguage) -> &'static [Order] {
    match language {
        AssistLanguage::Java => &[
            Order(&["*"], false),
            Order(&["*"], true),
            // IntelliJ IDEA。
            Order(&["*", "javax", "java"], false),
            // Eclipse。
            Order(&["java", "javax", "*"], false),
        ],
        AssistLanguage::Kotlin => &[
            Order(&["*"], false),
            Order(&["*"], true),
            Order(&["*", "java", "javax", "kotlin"], false),
        ],
        AssistLanguage::CSharp => &[Order(&["System", "*"], true), Order(&["*"], true)],
    }
}

impl Order {
    fn compare(self, a: &str, b: &str) -> Ordering {
        let Self(roots, ignores_case) = self;
        let rank = |path: &str| {
            let root = path.split('.').next().unwrap_or_default();
            let position = |root| roots.iter().position(|it| *it == root);
            position(root).or_else(|| position("*"))
        };
        rank(a).cmp(&rank(b)).then_with(|| {
            if ignores_case {
                let lower = |path: &str| path.to_lowercase();
                lower(a).cmp(&lower(b))
            } else {
                a.cmp(b)
            }
        })
    }
}

/// `imports` が `order` の順に並んでいれば、`path` の入る所。並んでいないか、空なら `None`。
fn place_in_order<'a>(imports: &[&'a Import], path: &str, order: Order) -> Option<Place<'a>> {
    if !imports.is_sorted_by(|a, b| order.compare(&a.path, &b.path).is_le()) {
        return None;
    }
    let next = imports.partition_point(|import| order.compare(&import.path, path).is_lt());
    let previous = next.checked_sub(1).map(|ix| imports[ix]);
    match (previous, imports.get(next).copied()) {
        // 空行で分けた組の境目なら、近いほうの組に入れる。
        (Some(previous), Some(next)) => {
            if shared_segments(&next.path, path) > shared_segments(&previous.path, path) {
                Some(Place::Before(next))
            } else {
                Some(Place::After(previous))
            }
        }
        (Some(previous), None) => Some(Place::After(previous)),
        (None, Some(next)) => Some(Place::Before(next)),
        (None, None) => None,
    }
}

/// 先頭から同じ語の数。
fn shared_segments(a: &str, b: &str) -> usize {
    a.split('.')
        .zip(b.split('.'))
        .take_while(|(a, b)| a == b)
        .count()
}

fn before(source: &str, import: &Import, statement: &str) -> (usize, String) {
    let start = import.range.start;
    let text = format!("{statement}{}{}", newline(source), indent(source, start));
    (start, text)
}

fn after(source: &str, import: &Import, statement: &str) -> Option<(usize, String)> {
    let end = import.range.end;
    let rest = source.get(end..)?;
    let line = rest.split('\n').next().unwrap_or_default();
    let newline = newline(source);
    let indent = indent(source, import.range.start);
    let trailing = line.trim();
    if line.len() < rest.len() && (trailing.is_empty() || trailing.starts_with("//")) {
        return Some((
            end + line.len() + 1,
            format!("{indent}{statement}{newline}"),
        ));
    }
    // 行の後ろに続くもの（次の文や、行をまたぐコメント）の前か、改行のないファイルの終わり。
    let offset = if trailing.starts_with("//") {
        end + line.len()
    } else {
        end
    };
    Some((offset, format!("{newline}{indent}{statement}")))
}

/// 最初の `import`。前後を空行で分ける。
fn first(source: &str, offset: usize, statement: &str) -> Option<(usize, String)> {
    let newline = newline(source);
    let before = source.get(..offset)?.trim_start_matches('\u{feff}');
    let after = source.get(offset..)?;
    let mut text = String::new();
    if !before.trim().is_empty() {
        if !before.ends_with('\n') {
            text.push_str(newline);
        }
        let last_line = before.strip_suffix('\n').unwrap_or(before);
        let last_line = last_line.rsplit('\n').next().unwrap_or_default();
        if !before.ends_with('\n') || !last_line.trim().is_empty() {
            text.push_str(newline);
        }
    }
    text.push_str(statement);
    text.push_str(newline);
    let next_line = after.split('\n').next().unwrap_or_default();
    if !next_line.trim().is_empty() {
        text.push_str(newline);
    }
    Some((offset, text))
}

/// 本文の改行コード。
fn newline(source: &str) -> &'static str {
    match source.split_once('\n') {
        Some((line, _)) if line.ends_with('\r') => "\r\n",
        _ => "\n",
    }
}

/// `offset` のある行の字下げ。`offset` の前に空白以外があれば空。
fn indent(source: &str, offset: usize) -> &str {
    let before = source.get(..offset).unwrap_or_default();
    let line = &before[before.rfind('\n').map_or(0, |ix| ix + 1)..];
    if line.chars().all(char::is_whitespace) {
        line
    } else {
        ""
    }
}

fn position_at(source: &str, offset: usize) -> Option<Position> {
    let before = source.get(..offset)?;
    let line = before.matches('\n').count();
    let column = before.chars().rev().take_while(|ch| *ch != '\n').count();
    Some(Position::new(
        u32::try_from(line).ok()?,
        u32::try_from(column).ok()?,
    ))
}
