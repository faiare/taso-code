[(line_comment) (bracket_comment)] @comment

(escape_sequence) @string.escape
(variable) @variable
["ENV" "CACHE"] @type

; 定義する関数とマクロの名前と、その引数。
(function_command
  (argument_list
    .
    (argument) @function))
(macro_command
  (argument_list
    .
    (argument) @function))
(function_command
  (argument_list
    (argument) @variable))
(macro_command
  (argument_list
    (argument) @variable))

; 値を入れる変数。
(normal_command
  (identifier) @function
  (argument_list
    .
    (argument) @variable)
  (#match? @function "^(?i:set|unset|option)$"))

((unquoted_argument) @boolean
  (#match? @boolean "^(?i:on|off|true|false|yes|no)$"))

((unquoted_argument) @number
  (#match? @number "^[0-9]+(\\.[0-9]+)*$"))

; 条件の演算子。
(if_condition
  (if_command
    (argument_list
      (argument
        (unquoted_argument) @keyword)))
  (#match? @keyword "^(NOT|AND|OR|COMMAND|POLICY|TARGET|TEST|DEFINED|IN_LIST|EXISTS|IS_NEWER_THAN|IS_DIRECTORY|IS_SYMLINK|IS_ABSOLUTE|MATCHES|(VERSION_|STR)?(LESS|GREATER|EQUAL|LESS_EQUAL|GREATER_EQUAL))$"))
(elseif_command
  (argument_list
    (argument
      (unquoted_argument) @keyword))
  (#match? @keyword "^(NOT|AND|OR|COMMAND|POLICY|TARGET|TEST|DEFINED|IN_LIST|EXISTS|IS_NEWER_THAN|IS_DIRECTORY|IS_SYMLINK|IS_ABSOLUTE|MATCHES|(VERSION_|STR)?(LESS|GREATER|EQUAL|LESS_EQUAL|GREATER_EQUAL))$"))

; `PRIVATE` や `REQUIRED` のような、大文字だけの引数の名前。
((unquoted_argument) @constant
  (#match? @constant "^[A-Z][A-Z0-9_]*$"))

[(quoted_argument) (bracket_argument) (unquoted_argument)] @string

((identifier) @keyword
  (#match? @keyword "^(?i:break|continue|return)$"))
(identifier) @function

[
  (if)
  (elseif)
  (else)
  (endif)
  (foreach)
  (endforeach)
  (while)
  (endwhile)
  (function)
  (endfunction)
  (macro)
  (endmacro)
  (block)
  (endblock)
] @keyword
