(comment) @comment

((key) @keyword
  (#eq? @keyword "export"))

(key) @attribute

(property
  [
    "="
    ":"
  ] @operator)

(value) @string

(escape) @string.escape

(substitution
  (key) @constant)

[
  "${"
  "}"
] @punctuation.special
