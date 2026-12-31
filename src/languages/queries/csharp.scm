([
  (name)
  (leading)
  (call)
  (scope)
] @keyword
  (#any-of? @keyword
    "abstract" "as" "async" "await" "base" "break" "case" "catch" "checked" "class" "const"
    "continue" "default" "delegate" "do" "else" "enum" "event" "explicit" "extern" "finally"
    "fixed" "for" "foreach" "goto" "if" "implicit" "in" "interface" "internal" "is" "lock"
    "nameof" "namespace" "new" "operator" "out" "override" "params" "private" "protected" "public"
    "readonly" "ref" "return" "sealed" "sizeof" "stackalloc" "static" "struct" "switch" "this"
    "throw" "try" "typeof" "unchecked" "unsafe" "using" "virtual" "volatile" "while"))

([
  (name)
  (leading)
] @keyword
  (#any-of? @keyword "and" "ascending" "descending" "get" "init" "not" "or" "set" "with"))

; 名前にも使える語は、後ろに語が続くときだけキーワード。
((leading) @keyword
  (#any-of? @keyword
    "by" "equals" "extension" "file" "from" "global" "group" "into" "join" "let" "on" "orderby"
    "partial" "record" "required" "scoped" "select" "unmanaged" "var" "when" "where" "yield"))

([
  (name)
  (leading)
  (scope)
] @type
  (#any-of? @type
    "bool" "byte" "char" "decimal" "double" "dynamic" "float" "int" "long" "nint" "nuint" "object"
    "sbyte" "short" "string" "uint" "ulong" "ushort" "void"))

([
  (name)
  (leading)
] @constant
  (#eq? @constant "null"))

; `URL url` の `URL`。定数ではない。
((leading) @type
  (#match? @type "^[A-Z][A-Z0-9]*$"))
