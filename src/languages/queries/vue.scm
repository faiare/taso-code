(comment) @comment

(tag_name) @tag

(erroneous_end_tag_name) @tag

(doctype) @constant

[
  (attribute_name)
  (directive_name)
  (directive_value)
  (directive_modifier)
  (dynamic_directive_inner_value)
] @attribute

(attribute
  (quoted_attribute_value) @string)

(attribute
  (attribute_value) @string)

(entity) @constant

[
  "{{"
  "}}"
] @punctuation.special

[
  "<"
  ">"
  "</"
  "/>"
] @punctuation.bracket
