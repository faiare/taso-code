([
  (name)
  (leading)
  (call)
  (generic)
] @keyword
  (#any-of? @keyword
    "alignas" "alignof" "and" "asm" "break" "case" "catch" "class" "co_await" "co_return" "co_yield"
    "concept" "const" "const_cast" "consteval" "constexpr" "constinit" "continue" "decltype"
    "default" "delete" "do" "dynamic_cast" "else" "enum" "explicit" "export" "extern" "for"
    "friend" "goto" "if" "inline" "mutable" "namespace" "new" "noexcept" "not" "operator" "or"
    "private" "protected" "public" "register" "reinterpret_cast" "requires" "return" "sizeof"
    "static" "static_assert" "static_cast" "struct" "switch" "template" "this" "thread_local"
    "throw" "try" "typedef" "typeid" "typename" "union" "using" "virtual" "volatile" "while"
    "xor"))

([
  (name)
  (leading)
] @keyword
  (#any-of? @keyword "final" "override"))

; 名前にも使える語は、後ろに語が続くときだけキーワード。
((leading) @keyword
  (#any-of? @keyword "import" "module"))

([
  (name)
  (leading)
  (call)
] @type
  (#any-of? @type
    "auto" "bool" "char" "char16_t" "char32_t" "char8_t" "double" "float" "int" "long" "short"
    "signed" "string" "string_view" "unsigned" "void" "wchar_t" "wstring"))

((name) @type
  (#match? @type "^[a-z][a-z0-9_]*_t$"))

; `[[nodiscard]]`
([
  (name)
  (call)
] @attribute
  (#any-of? @attribute "deprecated" "fallthrough" "likely" "maybe_unused" "nodiscard" "noreturn"
    "unlikely"))

; `std::` の後でも、型でないもの。
((scope) @variable
  (#any-of? @variable
    "cerr" "cin" "clog" "cout" "endl" "flush" "ignore" "npos" "nullopt" "nothrow"))

([
  (name)
  (leading)
] @constant
  (#eq? @constant "nullptr"))

; 下の、後ろに語が続く名前を型とみなすパターンより先に見る。
((leading) @boolean
  (#any-of? @boolean "false" "true"))

((leading) @keyword
  .
  (name) @type
  (#any-of? @keyword "class" "concept" "enum" "namespace" "struct" "typename" "union"))

; `size_t count` の `size_t`・`vector<int>` の `vector`・`std::` の `std`。
((leading) @type
  (#not-match? @type "^_*[A-Z][A-Z0-9]*_[A-Z0-9_]*$"))

[
  (generic)
  (scope)
] @type
