; JavaScript と TypeScript で共通の部分。TypeScript では typescript.scm を、JSX の書ける
; 言語では jsx.scm を前に足す。
[
  (comment)
  (hash_bang_line)
] @comment

(decorator
  [
    (identifier) @attribute
    (call_expression
      function: (identifier) @attribute)
  ])

[
  (function_declaration
    name: (identifier) @function)
  (function_expression
    name: (identifier) @function)
  (generator_function
    name: (identifier) @function)
  (generator_function_declaration
    name: (identifier) @function)
  (method_definition
    name: [
      (property_identifier)
      (private_property_identifier)
    ] @function)
]

; 関数を入れる名前は、値まで読んで初めて分かる。名前を変数として読んだ後に届くので、間に `=` か `:` を
; 挟まないと、部品が捨ててしまう（同じ範囲が続くと、先のものだけを使う）。
[
  "="
  ":"
] @operator

(variable_declarator
  name: (identifier) @function
  value: [
    (function_expression)
    (arrow_function)
  ])

(assignment_expression
  left: [
    (identifier) @function
    (member_expression
      property: (property_identifier) @function)
  ]
  right: [
    (function_expression)
    (arrow_function)
  ])

(pair
  key: (property_identifier) @function
  value: [
    (function_expression)
    (arrow_function)
  ])

(new_expression
  constructor: (identifier) @type)

(call_expression
  function: [
    (identifier) @function
    (member_expression
      property: [
        (property_identifier)
        (private_property_identifier)
      ] @function)
  ])

((identifier) @constant
  (#match? @constant "^_*[A-Z][A-Z0-9_]+$"))

((identifier) @type
  (#match? @type "^[A-Z]"))

[
  (identifier)
  (shorthand_property_identifier)
  (shorthand_property_identifier_pattern)
] @variable

[
  (property_identifier)
  (private_property_identifier)
] @property

(statement_identifier) @constant

((template_string) @string
  (#set! highlight.allow-overlap))

; 文字列の中の式は、文字列の色にしない。
((template_substitution) @embedded
  (#set! highlight.allow-overlap))

(string) @string

(escape_sequence) @string.escape

(regex) @string.regex

(number) @number

[
  (true)
  (false)
] @boolean

[
  (null)
  (undefined)
] @constant

[
  "as"
  "async"
  "await"
  "break"
  "case"
  "catch"
  "class"
  "const"
  "continue"
  "debugger"
  "default"
  "delete"
  "do"
  "else"
  "export"
  "extends"
  "finally"
  "for"
  "from"
  "function"
  "get"
  "if"
  "import"
  "in"
  "instanceof"
  "let"
  "new"
  "of"
  "return"
  "set"
  "static"
  "switch"
  "target"
  "throw"
  "try"
  "typeof"
  "var"
  "void"
  "while"
  "with"
  "yield"
  (this)
  (super)
] @keyword
