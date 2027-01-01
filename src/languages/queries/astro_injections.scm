; 付属のクエリは、ファイルの中の式をすべてつないで 1 つのコードとして読むので、離れた式の影響を受ける。
; 部分ごとに分けて読む。
((frontmatter_js_block) @injection.content
  (#set! injection.language "typescript"))

((script_element
  (raw_text) @injection.content)
  (#set! injection.language "typescript"))

((style_element
  (raw_text) @injection.content)
  (#set! injection.language "css"))

([
  (attribute_js_expr)
  (attribute_backtick_string)
] @injection.content
  (#set! injection.language "typescript"))

; 間に要素を挟む式（`{items.map((item) => <li>…</li>)}`）は、要素の前後をつないで読む。
((html_interpolation
  (permissible_text)+ @injection.content)
  (#set! injection.language "typescript"))
