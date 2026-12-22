; 先に合ったものだけでなく全部が効くので、`lang` の値ごとに重ならないように分ける。
((script_element
  (start_tag) @_tag
  (raw_text) @injection.content)
  (#not-match? @_tag "lang=")
  (#set! injection.language "javascript"))

((script_element
  (start_tag) @_tag
  (raw_text) @injection.content)
  (#match? @_tag "lang=[\"']ts[\"']")
  (#set! injection.language "typescript"))

((script_element
  (start_tag) @_tag
  (raw_text) @injection.content)
  (#match? @_tag "lang=[\"'][jt]sx[\"']")
  (#set! injection.language "tsx"))

((style_element
  (raw_text) @injection.content)
  (#set! injection.language "css"))

((interpolation
  (raw_text) @injection.content)
  (#set! injection.language "typescript"))

((directive_attribute
  (quoted_attribute_value
    (attribute_value) @injection.content))
  (#set! injection.language "typescript"))
