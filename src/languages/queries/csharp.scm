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
    "and" "by" "equals" "extension" "file" "from" "global" "group" "into" "join" "let" "not" "on"
    "or" "orderby" "partial" "record" "required" "scoped" "select" "unmanaged" "var" "when" "where"
    "yield"))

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
] @boolean
  (#any-of? @boolean "false" "true"))

([
  (name)
  (leading)
] @constant
  (#eq? @constant "null"))

((leading) @keyword
  .
  (call) @type
  (#eq? @keyword "new"))

; 定数。`Name` のように、型の後にある大文字で始まる名前は、プロパティなどの宣言。
((leading) @type
  .
  (name) @property
  (#not-any-of? @type
    "and" "as" "await" "case" "class" "enum" "equals" "event" "extension" "in" "interface" "into"
    "is" "namespace" "new" "not" "on" "or" "out" "record" "ref" "return" "struct" "throw" "using"
    "where" "abstract" "async" "const" "extern" "file" "global" "internal" "override" "params"
    "partial" "private" "protected" "public" "readonly" "required" "scoped" "sealed" "static"
    "unsafe" "virtual" "volatile" "from" "by" "join" "select" "yield" "else" "do" "goto")
  (#match? @type "^([A-Z]|bool|byte|char|decimal|double|dynamic|float|int|long|nint|nuint|object|sbyte|short|string|uint|ulong|ushort)")
  (#match? @property "^[A-Z]([A-Za-z0-9_]*[a-z][A-Za-z0-9_]*)?$"))

((punctuation) @operator
  .
  (name) @property
  (#any-of? @operator ">" "?" "]")
  (#match? @property "^[A-Z].*[a-z]"))

; `URL url` の `URL`。定数ではない。
((leading) @type
  (#match? @type "^[A-Z][A-Z0-9]*$"))

; `[Obsolete("...")]`
((punctuation) @operator
  .
  (call) @type
  (#eq? @operator "[")
  (#match? @type "^[A-Z]"))
