(comment) @comment

(function_definition
  name: (word) @function)

(command_name) @function

((command
  argument: (word) @constant)
  (#match? @constant "^-"))

(test_operator) @constant

[
  (variable_name)
  (special_variable_name)
] @variable

(simple_expansion
  "$" @variable)

([
  (string)
  (heredoc_body)
] @string
  (#set! highlight.allow-overlap))

[
  (raw_string)
  (ansi_c_string)
  (heredoc_start)
  (heredoc_end)
  (regex)
] @string

; 文字列の中のコマンドは、文字列の色にしない。
((command_substitution) @embedded
  (#set! highlight.allow-overlap))

[
  (number)
  (file_descriptor)
] @number

[
  "case"
  "declare"
  "do"
  "done"
  "elif"
  "else"
  "esac"
  "export"
  "fi"
  "for"
  "function"
  "if"
  "in"
  "local"
  "readonly"
  "select"
  "then"
  "typeset"
  "unset"
  "until"
  "while"
] @keyword
