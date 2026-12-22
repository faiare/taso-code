(comment) @comment

(variable_assignment
  name: (word) @constant)

(define_directive
  name: (word) @constant)

(variable_reference
  (word) @constant)

(targets
  (word) @function)

(variable_assignment
  value: (text) @string)

[
  (string)
  (raw_text)
] @string

[
  "ifeq"
  "ifneq"
  "ifdef"
  "ifndef"
  "else"
  "endif"
  "define"
  "endef"
  "include"
  "sinclude"
  "-include"
  "vpath"
  "undefine"
  "export"
  "unexport"
  "override"
  "private"
] @keyword

(function_call
  function: _ @keyword)

(automatic_variable) @constant

[
  "$"
  "$$"
] @punctuation.special
