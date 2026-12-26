([
  (name)
  (leading)
  (call)
  (generic)
  (scope)
] @keyword
  (#any-of? @keyword
    "as" "break" "class" "continue" "do" "else" "for" "fun" "if" "in" "interface" "is" "object"
    "package" "return" "super" "this" "throw" "try" "typealias" "typeof" "val" "var" "when"
    "while"))

([
  (name)
  (call)
] @keyword
  (#any-of? @keyword "catch" "constructor" "finally" "init"))

; 名前にも使える語は、後ろに語が続くときだけキーワード。
((leading) @keyword
  (#any-of? @keyword
    "abstract" "actual" "annotation" "by" "companion" "const" "crossinline" "data" "enum" "expect"
    "external" "final" "import" "infix" "inline" "inner" "internal" "lateinit" "noinline" "open"
    "operator" "out" "override" "private" "protected" "public" "reified" "sealed" "suspend"
    "tailrec" "vararg" "where"))

; `get()`・`suspend () -> Unit` のように、後ろに `(` が続くときも。
((call) @keyword
  (#any-of? @keyword "get" "internal" "private" "protected" "public" "set" "suspend"))

((member) @keyword
  (#eq? @keyword "class"))

([
  (name)
  (leading)
] @constant
  (#eq? @constant "null"))

; コンストラクター。
((call) @type
  (#match? @type "^[A-Z]"))
