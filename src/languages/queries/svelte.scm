(comment) @comment

[
  (tag_name)
  (erroneous_end_tag_name)
] @tag

(doctype) @constant

(snippet_name) @function

; `{#if}`・`{:else}`・`{/if}`・`{@render}` などの、印と語。
[
  (block_start_tag)
  (block_tag)
  (block_end_tag)
  (expression_tag)
  "as"
] @keyword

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
