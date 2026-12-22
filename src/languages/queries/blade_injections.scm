; `{{ }}` で分かれた中身を、つないで 1 つの文書として読む。
((raw_element
  (tag_name) @_tag
  (raw_text) @injection.content)
  (#match? @_tag "^(?i:script)$")
  (#set! injection.language "javascript")
  (#set! injection.combined))

((raw_element
  (tag_name) @_tag
  (raw_text) @injection.content)
  (#match? @_tag "^(?i:style)$")
  (#set! injection.language "css")
  (#set! injection.combined))
