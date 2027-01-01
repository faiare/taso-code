(comment) @comment
(hash_bang_line) @comment

(string) @string
(escape_sequence) @string.escape
(number) @number
[(true) (false)] @boolean
[(nil) (vararg_expression)] @constant

(variable_list
  attribute: (attribute
    (identifier) @attribute))

; 関数を定義する名前と、呼ぶ名前。
(function_declaration
  name: [
    (identifier) @function
    (dot_index_expression
      field: (identifier) @function)
    (method_index_expression
      method: (identifier) @function)
  ])

(function_call
  name: [
    (identifier) @function
    (dot_index_expression
      field: (identifier) @function)
    (method_index_expression
      method: (identifier) @function)
  ])

(field
  name: (identifier) @property)

(dot_index_expression
  field: (identifier) @property)

(method_index_expression
  method: (identifier) @property)

(goto_statement
  (identifier) @attribute)

(label_statement
  (identifier) @attribute)

((identifier) @keyword
  (#eq? @keyword "self"))

((identifier) @constant
  (#match? @constant "^[A-Z][A-Z_0-9]*$"))

(identifier) @variable

(break_statement) @keyword

[
  "and"
  "do"
  "else"
  "elseif"
  "end"
  "for"
  "function"
  "goto"
  "if"
  "in"
  "local"
  "not"
  "or"
  "repeat"
  "return"
  "then"
  "until"
  "while"
] @keyword
