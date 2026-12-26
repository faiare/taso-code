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

((call) @keyword
  (#any-of? @keyword "get" "set"))

; 名前にも使える語は、後ろに語が続くときだけキーワード。
((leading) @keyword
  (#any-of? @keyword
    "abstract" "actual" "annotation" "by" "companion" "const" "crossinline" "data" "enum" "expect"
    "external" "final" "import" "infix" "inline" "inner" "internal" "lateinit" "noinline" "open"
    "operator" "out" "override" "private" "protected" "public" "reified" "sealed" "suspend"
    "tailrec" "vararg" "where"))

; `private constructor(` と `override val` のほか、後ろに語が続かない所でも使う修飾子。
((call) @keyword
  (#any-of? @keyword "private" "protected" "internal" "public" "suspend"))

((member) @keyword
  (#eq? @keyword "class"))

((name) @boolean
  (#any-of? @boolean "false" "true"))

([
  (name)
  (leading)
] @constant
  (#eq? @constant "null"))

; コンストラクター。
((call) @type
  (#match? @type "^[A-Z]"))
