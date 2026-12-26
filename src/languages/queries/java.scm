([
  (name)
  (leading)
  (call)
] @keyword
  (#any-of? @keyword
    "abstract" "assert" "break" "case" "catch" "class" "const" "continue" "default" "do" "else"
    "enum" "extends" "final" "finally" "for" "goto" "if" "implements" "import" "instanceof"
    "interface" "native" "new" "package" "private" "protected" "public" "return" "static"
    "strictfp" "super" "switch" "synchronized" "this" "throw" "throws" "transient" "try" "volatile"
    "while"))

; 名前にも使える語は、後ろに語が続くときだけキーワード。
((leading) @keyword
  (#any-of? @keyword
    "exports" "module" "open" "opens" "permits" "provides" "record" "requires" "sealed" "var"
    "when" "yield"))

((member) @keyword
  (#any-of? @keyword "class" "new" "super" "this"))

([
  (name)
  (leading)
] @type
  (#any-of? @type "boolean" "byte" "char" "double" "float" "int" "long" "short" "void"))

((name) @boolean
  (#any-of? @boolean "false" "true"))

((name) @constant
  (#eq? @constant "null"))

; コンストラクター。
((leading) @keyword
  .
  (call) @type
  (#eq? @keyword "new"))

; 引数のある、列挙の値。
((call) @constant
  (#match? @constant "^[A-Z][A-Z0-9_]+$"))

((call) @type
  (#match? @type "^[A-Z]"))

; `URL url` の `URL`。定数ではない。
((leading) @type
  (#match? @type "^[A-Z][A-Z0-9]*$"))
