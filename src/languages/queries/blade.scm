[
  (comment)
  (html_comment)
  (php_comment)
] @comment

(doctype) @constant

(tag_name) @tag

[
  (directive_name)
  (php_tag)
  "{{"
  "}}"
  "{!!"
  "!!}"
] @keyword

(attribute_name) @attribute

(attribute_value) @string

(quoted_value
  [
    "\""
    "'"
  ] @string)

((variable) @keyword
  (#eq? @keyword "$this"))

(variable) @variable

(string) @string

(number) @number

((name) @boolean
  (#match? @boolean "^(?i:true|false|null)$"))

((name) @keyword
  (#any-of? @keyword
    "and" "array" "as" "break" "case" "catch" "class" "const" "continue" "default" "do" "echo"
    "else" "elseif" "endfor" "endforeach" "endif" "endwhile" "extends" "finally" "fn" "for"
    "foreach" "function" "global" "if" "implements" "include" "instanceof" "isset" "match" "namespace"
    "new" "or" "print" "private" "protected" "public" "readonly" "require" "return" "static"
    "switch" "throw" "try" "use" "while" "xor" "yield"))

; 関数かどうかは、続く `(` まで読んで初めて分かる。名前をほかの色で読んだ後に届くので、間に `(` を
; 挟まないと、部品が捨ててしまう（同じ範囲が続くと、先のものだけを使う）。
"(" @punctuation.bracket

((name) @function . "("
  (#not-any-of? @function
    "and" "array" "catch" "echo" "elseif" "fn" "for" "foreach" "function" "if" "include" "isset"
    "match" "or" "print" "require" "return" "switch" "use" "while" "xor"))

((name) @constant
  (#match? @constant "^_*[A-Z][A-Z0-9_]+$"))

((name) @type
  (#match? @type "^\\\\?[A-Z]"))

(name) @property
