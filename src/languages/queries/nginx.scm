(comment) @comment

[
  (keyword)
  "location"
  "if"
  "map"
] @keyword

(location_modifier) @operator

(location_route) @string.special

[
  (boolean)
  (auto)
] @boolean

[
  (constant)
  (level)
  (connection_method)
  (var)
  (variable)
] @constant

[
  (string_literal)
  (quoted_string_literal)
  (file)
] @string

[
  (numeric_literal)
  (time)
  (size)
  (mask)
  (cpumask)
] @number

[
  "{"
  "}"
] @punctuation.bracket

";" @punctuation.delimiter
