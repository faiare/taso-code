; タグで分かれた HTML を、つないで 1 つの文書として読む。
((content) @injection.content
  (#set! injection.language "html")
  (#set! injection.combined))

((code) @injection.content
  (#set! injection.language "javascript"))
