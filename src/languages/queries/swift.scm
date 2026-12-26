; `let get = 1` のような、キーワードと同じ名前の変数。
((leading) @keyword
  .
  (name) @variable
  (#any-of? @keyword "let" "var")
  (#not-any-of? @variable "self")
  (#match? @variable "^[a-z]"))

([
  (name)
  (leading)
  (call)
  (generic)
] @keyword
  (#any-of? @keyword
    "as" "associatedtype" "await" "break" "case" "catch" "class" "continue" "default" "defer"
    "deinit" "do" "else" "enum" "extension" "fallthrough" "fileprivate" "for" "func" "guard" "if"
    "import" "in" "init" "inout" "internal" "is" "let" "operator" "precedencegroup" "private"
    "protocol" "public" "repeat" "rethrows" "return" "self" "Self" "static" "struct" "subscript"
    "super" "switch" "throw" "throws" "try" "typealias" "var" "where" "while"))

([
  (name)
  (leading)
  (call)
] @keyword
  (#any-of? @keyword "async" "didSet" "get" "set" "willSet"))

((call) @keyword
  (#any-of? @keyword "unowned"))

; 名前にも使える語は、後ろに語が続くときだけキーワード。
((leading) @keyword
  (#any-of? @keyword
    "actor" "any" "borrowing" "consuming" "convenience" "dynamic" "each" "final" "indirect" "infix"
    "isolated" "lazy" "macro" "mutating" "nonisolated" "nonmutating" "open" "optional" "override"
    "package" "postfix" "prefix" "required" "sending" "some" "unowned" "weak"))

([
  (member)
  (method)
] @keyword
  (#any-of? @keyword "init" "self"))

((name) @boolean
  (#any-of? @boolean "false" "true"))

([
  (name)
  (leading)
] @constant
  (#eq? @constant "nil"))

; 型の初期化。
((call) @type
  (#match? @type "^[A-Z]"))

; `URL` は型。Swift の定数は、小文字で始める。
([
  (name)
  (leading)
] @type
  (#match? @type "^[A-Z][A-Z0-9]*$"))
