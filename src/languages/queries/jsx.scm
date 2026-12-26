; 小文字で始まる名前は HTML の要素で、ほかはコンポーネント。
([
  (jsx_opening_element
    name: (identifier) @tag)
  (jsx_closing_element
    name: (identifier) @tag)
  (jsx_self_closing_element
    name: (identifier) @tag)
]
  (#match? @tag "^[a-z]"))

[
  (jsx_opening_element
    name: [
      (identifier) @type
      (member_expression
        property: (property_identifier) @type)
    ])
  (jsx_closing_element
    name: [
      (identifier) @type
      (member_expression
        property: (property_identifier) @type)
    ])
  (jsx_self_closing_element
    name: [
      (identifier) @type
      (member_expression
        property: (property_identifier) @type)
    ])
]

(jsx_attribute
  (property_identifier) @attribute)

(jsx_attribute
  (jsx_namespace_name
    (identifier) @attribute))

(html_character_reference) @constant
