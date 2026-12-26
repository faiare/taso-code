[
  (line_comment)
  (block_comment)
] @comment

(attribute_item) @attribute

(inner_attribute_item) @attribute

(attribute
  (identifier) @attribute)

(attribute
  (scoped_identifier
    (identifier) @attribute))

(attribute
  (token_tree
    (identifier) @attribute))

(attribute
  (token_tree
    (token_tree
      (identifier) @attribute)))

; 大文字で始まるものは、タプルの構造体と列挙子。
((call_expression
  function: [
    (identifier) @type
    (scoped_identifier
      name: (identifier) @type)
  ])
  (#match? @type "^[A-Z]"))

(call_expression
  function: [
    (identifier) @function
    (scoped_identifier
      name: (identifier) @function)
    (field_expression
      field: (field_identifier) @function)
  ])

(generic_function
  function: [
    (identifier) @function
    (scoped_identifier
      name: (identifier) @function)
    (field_expression
      field: (field_identifier) @function)
  ])

(macro_invocation
  macro: [
    (identifier) @function
    (scoped_identifier
      name: (identifier) @function)
  ])

(macro_invocation
  "!" @function)

(macro_definition
  name: (identifier) @function)

(function_item
  name: (identifier) @function)

(function_signature_item
  name: (identifier) @function)

; モジュールの名前。
(mod_item
  name: (identifier) @type)

(extern_crate_declaration
  name: (identifier) @type)

(scoped_identifier
  path: (identifier) @type)

(scoped_identifier
  path: (scoped_identifier
    name: (identifier) @type))

(scoped_type_identifier
  path: (identifier) @type)

(scoped_type_identifier
  path: (scoped_identifier
    name: (identifier) @type))

(scoped_use_list
  path: (identifier) @type)

(scoped_use_list
  path: (scoped_identifier
    name: (identifier) @type))

(use_wildcard
  (identifier) @type)

(use_wildcard
  (scoped_identifier
    name: (identifier) @type))

((use_declaration
  argument: [
    (identifier) @type
    (scoped_identifier
      name: (identifier) @type)
  ])
  (#not-match? @type "^[A-Z][A-Z0-9_]+$"))

[
  (type_identifier)
  (primitive_type)
  (fragment_specifier)
] @type

[
  (field_identifier)
  (shorthand_field_identifier)
] @property

(lifetime) @attribute

(lifetime
  (identifier) @attribute)

(label) @attribute

(label
  (identifier) @attribute)

((identifier) @constant
  (#match? @constant "^_*[A-Z][A-Z0-9_]+$"))

((identifier) @type
  (#match? @type "^[A-Z]"))

[
  (identifier)
  (metavariable)
] @variable

[
  "as"
  "async"
  "await"
  "break"
  "const"
  "continue"
  "default"
  "dyn"
  "else"
  "enum"
  "extern"
  "fn"
  "for"
  "gen"
  "if"
  "impl"
  "in"
  "let"
  "loop"
  "macro_rules!"
  "match"
  "mod"
  "move"
  "pub"
  "raw"
  "ref"
  "return"
  "static"
  "struct"
  "trait"
  "type"
  "union"
  "unsafe"
  "use"
  "where"
  "while"
  "yield"
  (crate)
  (mutable_specifier)
  (self)
  (super)
] @keyword

[
  (char_literal)
  (string_literal)
  (raw_string_literal)
] @string

(escape_sequence) @string.escape

(boolean_literal) @boolean

[
  (integer_literal)
  (float_literal)
] @number
