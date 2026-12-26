([
  (name)
  (leading)
  (call)
] @keyword
  (#any-of? @keyword
    "assert" "async" "await" "break" "case" "catch" "class" "const" "continue" "default" "do"
    "else" "enum" "extends" "final" "finally" "for" "if" "in" "is" "new" "rethrow" "return" "super"
    "switch" "this" "throw" "try" "var" "while" "with" "yield"))

; 名前にも使える語は、後ろに語が続くときだけキーワード。
((leading) @keyword
  (#any-of? @keyword
    "abstract" "as" "base" "covariant" "deferred" "export" "extension" "external" "factory" "get"
    "hide" "implements" "import" "interface" "late" "library" "mixin" "of" "on" "operator" "part"
    "required" "sealed" "set" "show" "static" "typedef" "when"))

; `import 'a.dart'`・`operator ==`
((name) @keyword
  (#any-of? @keyword "export" "import" "of" "operator" "part" "sync"))

([
  (name)
  (leading)
] @type
  (#any-of? @type "bool" "double" "dynamic" "int" "num" "void"))

((name) @boolean
  (#any-of? @boolean "false" "true"))

((name) @constant
  (#eq? @constant "null"))

; コンストラクター。
((call) @type
  (#match? @type "^_*[A-Z]"))

; `URL url` の `URL`。定数ではない。
((leading) @type
  (#match? @type "^[A-Z][A-Z0-9]*$"))
