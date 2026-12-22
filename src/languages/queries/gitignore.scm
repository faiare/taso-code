; properties の文法を借りる。`!` で始まる行もその文法ではコメントなので、先に取り分ける。
((comment) @keyword
  (#match? @keyword "^!"))

(comment) @comment

(key) @string

(value) @string
