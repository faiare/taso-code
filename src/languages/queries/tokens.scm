; `crates/tree-sitter-tokens` の文法で読む言語（SQL を除く）に共通の部分。キーワードなどの、言語ごとのもの
; （`java.scm` など）を前に足す。
(comment) @comment

(string) @string

(escape) @string.escape

(number) @number

(annotation) @attribute

(directive) @keyword

([
  (name)
  (leading)
] @boolean
  (#any-of? @boolean "false" "true"))

(type) @type

(method) @function

([
  (name)
  (leading)
  (scope)
  (member)
] @constant
  (#match? @constant "^_*[A-Z][A-Z0-9_]+$"))

(member) @property

([
  (name)
  (leading)
  (generic)
  (scope)
] @type
  (#match? @type "^[_$]*[A-Z]"))

(call) @function

[
  (name)
  (leading)
  (generic)
  (scope)
] @variable
