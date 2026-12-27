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
        || outline
            .imports
            .iter()
            .any(|import| provides(language, source, import, name) == Some(false))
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
        .any(|import| provides(language, source, import, name) == Some(true));
    let enclosed = outline
        .package
        .as_deref()
        .and_then(|package| package.strip_prefix(name.package))
        // C# では、外側の名前空間のものも、そのまま使える。
        .is_some_and(|rest| {
            rest.is_empty() || language == AssistLanguage::CSharp && rest.starts_with('.')
        });
    let implicit = match language {
        AssistLanguage::Java => java::IMPLICIT,
        AssistLanguage::Kotlin => kotlin::IMPLICIT,
        AssistLanguage::CSharp if writes_implicit_usings(source, outline) => &[],
        AssistLanguage::CSharp => csharp::IMPLICIT,
    };
    imported || enclosed || implicit.contains(&name.package)
}

/// `import` で、`name` の名前がそのまま `name` を指すようになるか。別のものを指すなら `Some(false)`、
/// この名前に関わらなければ `None`。
fn provides(
    language: AssistLanguage,
    source: &str,
    import: &Import,
    name: &LibraryName,
) -> Option<bool> {
    let path = &import.path;
    match form(source, import) {
        Form::Alias(alias) => (alias == name.name).then(|| is_full_name(path, name)),
        Form::Other => None,
        Form::Plain | Form::Global if language == AssistLanguage::CSharp => {
            (path == name.package).then_some(true)
        }
        Form::Plain | Form::Global => match path.rsplit_once('.') {
            Some((package, "*")) => (package == name.package).then_some(true),
            _ => (path.rsplit('.').next() == Some(name.name)).then(|| is_full_name(path, name)),
        },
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
    if let Some((left, _)) = text.split_once('=') {
        let alias = left.split_whitespace().next_back();
        return alias.map_or(Form::Other, Form::Alias);
    }
    let mut words = text.split_whitespace();
    let is_global = words.next() == Some("global");
    if is_global {
        words.next();
    }
    match (words.next(), words.next()) {
        (Some("static" | "module"), _) => Form::Other,
        (_, Some("as")) => words.next().map_or(Form::Other, |alias| {
            Form::Alias(alias.trim_end_matches(';').trim_matches('`'))
        }),
        _ if is_global => Form::Global,
        _ => Form::Plain,
    }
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
    let unconditional = unconditional_imports(source, &outline.imports);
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
    let root = path.split('.').next();
    let related: Vec<&Import> = plain
        .iter()
        .copied()
        .filter(|import| import.path.split('.').next() == root)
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
fn unconditional_imports<'a>(source: &str, imports: &'a [Import]) -> Vec<&'a Import> {
    let mut depth = 0_usize;
    let mut read = 0;
    imports
        .iter()
        .filter(|import| {
            let start = import.range.start;
            for line in source.get(read..start).unwrap_or_default().lines() {
                let directive = line.trim_start().strip_prefix('#').map(str::trim_start);
                if directive.is_some_and(|it| it.starts_with("if")) {
                    depth += 1;
                } else if directive.is_some_and(|it| it.starts_with("endif")) {
                    depth = depth.saturating_sub(1);
                }
            }
            read = start;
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
            // Eclipse。IntelliJ IDEA の並び（`java` が最後）は、`place` の後半で足りる。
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
                a.to_lowercase().cmp(&b.to_lowercase())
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
    let ix = imports.partition_point(|import| order.compare(&import.path, path).is_lt());
    let previous = ix.checked_sub(1).map(|ix| imports[ix]);
    let shared = |import: &Import| shared_segments(&import.path, path);
    match imports.get(ix) {
        // 空行で分けた組の境目なら、近いほうの組に入れる。
        Some(next) if previous.is_none_or(|previous| shared(next) > shared(previous)) => {
            Some(Place::Before(next))
        }
        _ => previous.map(Place::After),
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
    let next_line = source.get(offset..)?.lines().next().unwrap_or_default();
    let written = before.trim_end();
    // `import` の前に、空行が 1 つあるようにする。
    let missing = if written.is_empty() {
        0
    } else {
        2_usize.saturating_sub(before[written.len()..].matches('\n').count())
    };
    let mut text = newline.repeat(missing) + statement + newline;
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
