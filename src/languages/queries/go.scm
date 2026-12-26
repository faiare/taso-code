(comment) @comment

(function_declaration
  name: (identifier) @function)

(method_declaration
  name: (field_identifier) @function)

(method_elem
  name: (field_identifier) @function)

(call_expression
  function: [
    (identifier) @function
    (selector_expression
      field: (field_identifier) @function)
  ])

(const_spec
  name: (identifier) @constant)

(keyed_element
  .
  (literal_element
    (identifier) @property))

[
  (type_identifier)
  (package_identifier)
] @type

(field_identifier) @property

(label_name) @constant

((identifier) @constant
  (#match? @constant "^[A-Z][A-Z0-9_]+$"))

[
  (identifier)
  (blank_identifier)
] @variable

[
  (interpreted_string_literal)
  (raw_string_literal)
  (rune_literal)
] @string

(escape_sequence) @string.escape

[
  (int_literal)
  (float_literal)
  (imaginary_literal)
] @number

[
  (true)
  (false)
] @boolean

[
  (nil)
  (iota)
] @constant

[
  "break"
  "case"
  "chan"
  "const"
  "continue"
  "default"
  "defer"
  "else"
  "fallthrough"
  "for"
  "func"
  "go"
  "goto"
  "if"
  "import"
  "interface"
  "map"
  "package"
  "range"
  "return"
  "select"
  "struct"
  "switch"
  "type"
  "var"
] @keyword
