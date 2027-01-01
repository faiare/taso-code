(comment) @comment

[
  (tag_name)
  (erroneous_end_tag_name)
] @tag

(doctype) @constant

(attribute_name) @attribute

[
  (quoted_attribute_value)
  (attribute_value)
] @string

[
  "{"
  "}"
] @punctuation.special

[
  "<"
  ">"
  "</"
  "/>"
] @punctuation.bracket

(frontmatter
  "---" @punctuation.special)
