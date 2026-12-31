/**
 * Java・Kotlin・Swift・C#・C++・Dart・SQL・Ruby で共有する、字句だけの文法。色を付けるのに要る分だけを読む。
 *
 * - 構文は組み立てず、語・文字列・コメントなどを平らに並べる。どの並びも正しいので、書きかけのコードでも
 *   誤りの節ができず、後ろの色が崩れない。
 * - 語の切り出しは、言語による違い（方言）と文字列の中の式を扱うため、すべて `src/scanner.c` で行う。
 *   `tokens` の順番は、`scanner.c` の `TokenType` と揃える。
 * - キーワードと型の見分けは、言語ごとのクエリで行う。
 */
const tokens = [
  'comment',
  'string',
  // 文字列の中の `\n` など。
  'escape',
  // 文字列の中の式の、始まりと終わりの区切り。
  'interpolation',
  'number',
  // `@Override`
  'annotation',
  // `#if`。Ruby の `:name`。
  'directive',
  'name',
  // 同じ行で、後ろに語が続く名前（`String name` の `String`）。
  'leading',
  // 後ろに `(` の続く名前。
  'call',
  // 後ろに `<...>` の続く名前。
  'generic',
  // 後ろに `::` の続く名前。Swift では、`let`・`var` で宣言する名前にも使う。
  'scope',
  // 前か後ろの語から、型と分かる名前（C++ の `struct node`・C# と Java の `new User(` など）。
  'type',
  // `.` の後の名前と、そのうち `(` の続くもの。
  'member',
  'method',
  'punctuation',
];

module.exports = grammar({
  name: 'tokens',
  externals: $ => tokens.map(token => $[token]),
  rules: {
    source: $ => repeat(choice(...tokens.map(token => $[token]))),
  },
});
