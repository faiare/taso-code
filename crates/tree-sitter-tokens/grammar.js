/**
 * Java・Kotlin・Swift・C#・C++・Dart・SQL で共有する、字句だけの文法。色を付けるのに要る分だけを読む。
 *
 * - 構文は組み立てず、語・文字列・コメントなどを平らに並べる。どの並びも正しいので、書きかけのコードでも
 *   誤りの節ができず、後ろの色が崩れない。
 * - 語の切り出しは、言語による違い（方言）と文字列の中の式を扱うため、すべて `src/scanner.c` で行う。
 *   ここにある節の順番は、`scanner.c` の `TokenType` と揃える。
 * - キーワードと型の見分けは、言語ごとのクエリで行う。
 */
module.exports = grammar({
  name: 'tokens',
  externals: $ => [
    $.comment,
    $.string,
    $.escape,
    $.interpolation,
    $.number,
    $.annotation,
    $.directive,
    $.name,
    $.leading,
    $.call,
    $.generic,
    $.scope,
    $.member,
    $.method,
    $.punctuation,
  ],
  extras: _ => [/\s/],
  rules: {
    source: $ => repeat(choice(
      $.comment,
      $.string,
      // 文字列の中の `\n` など。
      $.escape,
      // 文字列の中の式の、始まりと終わりの区切り。
      $.interpolation,
      $.number,
      // `@Override`
      $.annotation,
      // `#if`
      $.directive,
      $.name,
      // 同じ行で、後ろに語が続く名前（`String name` の `String`）。
      $.leading,
      // 後ろに `(` の続く名前。
      $.call,
      // 後ろに `<...>` の続く名前。
      $.generic,
      // 後ろに `::` の続く名前。
      $.scope,
      // `.` の後の名前と、そのうち `(` の続くもの。
      $.member,
      $.method,
      $.punctuation,
    )),
  },
});
