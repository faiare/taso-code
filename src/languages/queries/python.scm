(comment) @comment

((string) @string
  (#set! highlight.allow-overlap))

; f 文字列の中の式は、文字列の色にしない。
((interpolation) @embedded
  (#set! highlight.allow-overlap))

(escape_sequence) @string.escape

(decorator
  [
    "@" @attribute
    (identifier) @attribute
    (attribute
      (identifier) @attribute)
    (call
      function: [
        (identifier) @attribute
        (attribute
          (identifier) @attribute)
      ])
  ])

(function_definition
  name: (identifier) @function)

(class_definition
  name: (identifier) @type)

; 小文字の名前（`list` など）も、型を書く所では型。
(type
  [
    (identifier) @type
    (generic_type
      (identifier) @type)
    (attribute
      attribute: (identifier) @type)
    (binary_operator
      (identifier) @type)
  ])

((call
  function: (identifier) @type)
  (#match? @type "^[A-Z]"))

(call
  function: [
    (identifier) @function
    (attribute
      attribute: (identifier) @function)
  ])

(keyword_argument
  name: (identifier) @attribute)

; モジュールの名前。
(import_statement
  name: [
    (dotted_name
      (identifier) @type)
    (aliased_import
      name: (dotted_name
        (identifier) @type)
      alias: (identifier) @type)
  ])

(import_from_statement
  module_name: [
    (dotted_name
      (identifier) @type)
    (relative_import
      (dotted_name
        (identifier) @type))
  ])

((identifier) @keyword
  (#any-of? @keyword "self" "cls"))

((identifier) @constant
  (#match? @constant "^_*[A-Z][A-Z0-9_]+$"))

(attribute
  attribute: (identifier) @property)

((identifier) @type
  (#match? @type "^[A-Z]"))

(identifier) @variable

[
  (true)
  (false)
] @boolean

(none) @constant

[
  (integer)
  (float)
] @number

[
  "and"
  "as"
  "assert"
  "async"
  "await"
  "break"
  "case"
  "class"
  "continue"
  "def"
  "del"
  "elif"
  "else"
  "except"
  "exec"
  "finally"
  "for"
  "from"
  "global"
  "if"
  "import"
  "in"
  "is"
  "is not"
  "lambda"
  "match"
  "nonlocal"
  "not"
  "not in"
  "or"
  "pass"
  "print"
  "raise"
  "return"
  "try"
  "type"
  "while"
  "with"
  "yield"
] @keyword
