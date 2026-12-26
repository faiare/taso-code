(comment) @comment

[
  "break"
  "case"
  "const"
  "constexpr"
  "continue"
  "default"
  "do"
  "else"
  "enum"
  "extern"
  "for"
  "goto"
  "if"
  "inline"
  "register"
  "restrict"
  "return"
  "sizeof"
  "static"
  "struct"
  "switch"
  "typedef"
  "union"
  "volatile"
  "while"
] @keyword

[
  "#define"
  "#elif"
  "#elifdef"
  "#elifndef"
  "#else"
  "#endif"
  "#if"
  "#ifdef"
  "#ifndef"
  "#include"
  (preproc_directive)
] @keyword

(preproc_defined
  "defined" @keyword)

(preproc_def
  name: (identifier) @constant)

(preproc_function_def
  name: (identifier) @function)

(call_expression
  function: (identifier) @function)

(call_expression
  function: (field_expression
    field: (field_identifier) @function))

(function_declarator
  declarator: (identifier) @function)

[
  (type_identifier)
  (primitive_type)
  (sized_type_specifier)
] @type

(field_identifier) @property

(statement_identifier) @constant

(enumerator
  name: (identifier) @constant)

((identifier) @constant
  (#match? @constant "^[A-Z][A-Z0-9_]+$"))

[
  (string_literal)
  (system_lib_string)
  (char_literal)
] @string

(number_literal) @number

[
  (true)
  (false)
] @boolean

(null) @constant

(identifier) @variable
