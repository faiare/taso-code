; 付属のクエリは、ファイルの中の式をすべてつないで 1 つのコードとして読むので、離れた式の影響を受ける。
; 部分ごとに分けて読む。
((script_element
  (raw_text) @injection.content)
  (#set! injection.language "typescript"))

((style_element
  (raw_text) @injection.content)
  (#set! injection.language "css"))

((svelte_raw_text) @injection.content
  (#set! injection.language "typescript"))
