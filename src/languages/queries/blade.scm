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

(variable) @property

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

((name) @function . "(")

((name) @type
  (#match? @type "^\\\\?[A-Z]"))
