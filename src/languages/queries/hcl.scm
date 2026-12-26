(comment) @comment

(body
  (block
    .
    (identifier) @keyword))

(block
  (identifier) @type)

(attribute
  (identifier) @attribute)

(object_elem
  key: (expression
    (variable_expr
      (identifier) @attribute)))

(function_call
  (identifier) @function)

(get_attr
  (identifier) @property)

(identifier) @variable

(string_lit) @string

[
  (quoted_template_start)
  (quoted_template_end)
  (template_literal)
] @string

[
  (heredoc_start)
  (heredoc_identifier)
] @keyword

(numeric_lit) @number

(bool_lit) @boolean

(null_lit) @constant

[
  (template_interpolation_start)
  (template_interpolation_end)
  (template_directive_start)
  (template_directive_end)
] @punctuation.special

[
  "for"
  "in"
  "if"
  "else"
  "endif"
  "endfor"
] @keyword
