/**
 * Blade の文法。色を付けるのに要る分だけを読む。
 *
 * - 要素とディレクティブを入れ子にせず、平らに並べる。`@if` の中で `<div>` だけを開くような、
 *   対になっていない書き方でも崩れない。独自のディレクティブも、名前の一覧なしで読める。
 * - PHP の式は語に分けるだけにする。キーワードと関数の見分けは、表を増やさないようクエリで行う。
 * - 閉じていないコメントは、ファイルの終わりまでとする。コメントでないとみなすと、書きかけの `{{--` の
 *   たびにファイルの終わりまで読み直し、時間が長さの二乗で増える。
 * - 本文・属性の値・`<script>` の中身は、区切りの見分けに先読みが要るので `src/scanner.c` で読む。
 */
module.exports = grammar({
  name: 'blade',
  externals: $ => [$.text, $.raw_text, $._double_quoted, $._single_quoted, $._open],
  rules: {
    template: $ => repeat(choice($._blade, $.raw_element, $.tag, $.html_comment, $.doctype, $.text)),

    _blade: $ => choice($.comment, $.echo, $.php, $.directive),
    comment: _ => seq('{{--', /([^-]|-+[^-}]|-\}|--+\}[^}])*(-+\}?|--+\}\})?/),
    echo: $ => seq(choice('{{', '{!!'), repeat(choice($._php, '(', ')')), choice('}}', '!!}')),
    php: $ => seq(
      choice(alias('@php', $.directive_name), $.php_tag),
      repeat(choice($._php, '(', ')')),
      choice(alias('@endphp', $.directive_name), alias('?>', $.php_tag)),
    ),
    php_tag: _ => /<\?(php|=)?/,
    directive: $ => choice(
      seq($.directive_name, optional(seq(alias($._open, '('), $._arguments))),
      // 括弧の付いた `@php(...)` は、`@endphp` までのブロックではない。
      seq(alias(/@php[ \t]*\(/, $.directive_name), $._arguments),
    ),
    _arguments: $ => seq(repeat(choice($._php, $._group)), ')'),
    // `@click.prevent` のような、属性の名前にも使う。
    directive_name: _ => /@[A-Za-z][A-Za-z0-9_:.\-]*/,
    _group: $ => seq('(', repeat(choice($._php, $._group)), ')'),

    _php: $ => choice($.variable, $.string, $.number, $.php_comment, $.name, $._other),
    name: _ => /[A-Za-z_\\\u0080-\u{10ffff}][A-Za-z0-9_\\\u0080-\u{10ffff}]*/u,
    variable: _ => /\$[A-Za-z_\u0080-\u{10ffff}][A-Za-z0-9_\u0080-\u{10ffff}]*/u,
    string: _ => /'([^'\\]|\\[\s\S])*'|"([^"\\]|\\[\s\S])*"/,
    number: _ => /[0-9][0-9_.]*/,
    php_comment: _ => /(\/\/|#)([^\n?}]|\?[^>\n]|\}[^}\n])*|\/\*([^*]|\*+[^*\/])*\*+\//,
    _other: _ => token(prec(-1, /[^\s()]/)),

    raw_element: $ => seq(
      '<', alias($._raw_name, $.tag_name), repeat($._attribute),
      choice('/>', seq('>', repeat(choice($._blade, $.raw_text)), '</', alias($._raw_name, $.tag_name), '>')),
    ),
    _raw_name: _ => /script|style/i,

    tag: $ => seq(choice('<', '</'), $.tag_name, repeat($._attribute), choice('>', '/>')),
    tag_name: _ => /[A-Za-z][A-Za-z0-9:._\-]*/,
    _attribute: $ => choice(
      $._blade,
      $.attribute_name,
      // `@click="..."` は、ディレクティブではなく属性。
      prec(1, seq(alias($.directive_name, $.attribute_name), $._equals)),
      $._equals,
      $.quoted_value,
      $._stray,
    ),
    _equals: $ => prec.right(seq('=', optional(alias($.attribute_name, $.attribute_value)))),
    attribute_name: _ => token(prec(-1, /[^\s<>"'\/={@][^\s<>"'\/={]*/)),
    _stray: _ => token(prec(-2, /[{\/@]/)),
    quoted_value: $ => choice(
      seq('"', repeat(choice($._blade, alias($._double_quoted, $.attribute_value))), '"'),
      seq("'", repeat(choice($._blade, alias($._single_quoted, $.attribute_value))), "'"),
    ),

    html_comment: _ => seq('<!--', /([^-]|-[^-]|--+[^->])*(-+|--+>)?/),
    doctype: _ => /<![A-Za-z][^<>]*>/,
  },
});
