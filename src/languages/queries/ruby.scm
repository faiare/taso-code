; `if:` のような引数の名前と `.class` は、スキャナが `member` に分けるので、ここには届かない。
([
  (name)
  (call)
] @keyword
  (#any-of? @keyword
    "BEGIN" "END" "alias" "and" "begin" "break" "case" "class" "def" "defined?" "do" "else" "elsif"
    "end" "ensure" "extend" "for" "if" "in" "include" "module" "module_function" "next" "not" "or"
    "prepend" "private" "protected" "public" "raise" "redo" "rescue" "retry" "return" "self"
    "super" "then" "undef" "unless" "until" "when" "while" "yield"))

((name) @constant
  (#eq? @constant "nil"))

; `:name`
(directive) @constant
