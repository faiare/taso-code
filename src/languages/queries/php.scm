[
  (php_tag)
  (php_end_tag)
] @tag

(comment) @comment

; `$` と名前は別のノードなので、どちらにも同じ色を付ける。
((variable_name) @keyword
  (#eq? @keyword "$this"))

((variable_name
  (name) @keyword)
  (#eq? @keyword "this"))

(property_element
  (variable_name) @property)

(property_element
  (variable_name
    (name) @property))

(property_promotion_parameter
  name: (variable_name) @property)

(property_promotion_parameter
  name: (variable_name
    (name) @property))

(scoped_property_access_expression
  name: (variable_name) @property)

(scoped_property_access_expression
  name: (variable_name
    (name) @property))

(variable_name) @variable

(variable_name
  (name) @variable)

(function_definition
  name: (name) @function)

(method_declaration
  name: (name) @function)

(function_call_expression
  function: [
    (name) @function
    (qualified_name
      (name) @function)
    (relative_name
      (name) @function)
  ])

(scoped_call_expression
  name: (name) @function)

(member_call_expression
  name: (name) @function)

(nullsafe_member_call_expression
  name: (name) @function)

(namespace_use_clause
  type: "function"
  [
    (name) @function
    (qualified_name
      (name) @function)
    alias: (name) @function
  ])

(namespace_use_clause
  type: "const"
  [
    (name) @constant
    (qualified_name
      (name) @constant)
    alias: (name) @constant
  ])

(member_access_expression
  name: (name) @property)

(nullsafe_member_access_expression
  name: (name) @property)

(argument
  name: (name) @attribute)

(attribute
  [
    (name) @attribute
    (qualified_name
      (name) @attribute)
  ])

(const_element
  (name) @constant)

(enum_case
  name: (name) @constant)

((class_constant_access_expression
  (name) @keyword .)
  (#eq? @keyword "class"))

((name) @constant
  (#match? @constant "^_*[A-Z][A-Z0-9_]+$"))

; クラス・インターフェース・トレイト・名前空間。
(name) @type

[
  (primitive_type)
  (cast_type)
] @type

[
  "and"
  "as"
  "break"
  "case"
  "catch"
  "class"
  "clone"
  "const"
  "continue"
  "declare"
  "default"
  "do"
  "echo"
  "else"
  "elseif"
  "enddeclare"
  "endfor"
  "endforeach"
  "endif"
  "endswitch"
  "endwhile"
  "enum"
  "exit"
  "extends"
  "finally"
  "fn"
  "for"
  "foreach"
  "function"
  "global"
  "goto"
  "if"
  "implements"
  "include"
  "include_once"
  "instanceof"
  "insteadof"
  "interface"
  "match"
  "namespace"
  "new"
  "or"
  "print"
  "require"
  "require_once"
  "return"
  "switch"
  "throw"
  "trait"
  "try"
  "use"
  "while"
  "xor"
  "yield"
  "yield from"
  (abstract_modifier)
  (final_modifier)
  (readonly_modifier)
  (relative_scope)
  (static_modifier)
  (var_modifier)
  (visibility_modifier)
] @keyword

(function_static_declaration
  "static" @keyword)

(array_creation_expression
  "array" @function)

(list_literal
  "list" @function)

([
  (encapsed_string)
  (heredoc)
] @string
  (#set! highlight.allow-overlap))

[
  (string)
  (nowdoc)
] @string

(escape_sequence) @string.escape

(boolean) @boolean

(null) @constant

[
  (integer)
  (float)
] @number
