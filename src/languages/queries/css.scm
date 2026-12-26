[
  (comment)
  (js_comment)
] @comment

(pseudo_element_selector
  (tag_name) @attribute)

(pseudo_class_selector
  (class_name) @attribute)

[
  (tag_name)
  (nesting_selector)
  (universal_selector)
] @tag

(attribute_selector
  (plain_value) @string)

(attribute_name) @attribute

((property_name) @variable
  (#match? @variable "^--"))

((plain_value) @variable
  (#match? @variable "^--"))

[
  (class_name)
  (id_name)
  (namespace_name)
  (property_name)
  (feature_name)
] @property

[
  (plain_value)
  (keyframes_name)
  (keyword_query)
] @constant

(function_name) @function

[
  "@media"
  "@import"
  "@charset"
  "@namespace"
  "@supports"
  "@keyframes"
  "and"
  "or"
  "not"
  "only"
  (at_keyword)
  (to)
  (from)
  (important)
] @keyword

[
  (string_value)
  (color_value)
] @string

[
  (integer_value)
  (float_value)
  (unit)
] @number
