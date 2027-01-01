(comment) @comment

(escape_sequence) @string.escape
(string) @string
(reserved_identifier) @string
["\"proto2\"" "\"proto3\""] @string

[(int_lit) (float_lit)] @number
[(true) (false)] @boolean

(package
  (full_ident
    (identifier) @type))

; `option` と `[ ]` の中の名前。
(option
  (full_ident
    (identifier) @attribute))
(option
  (identifier) @attribute)
(field_option
  (full_ident
    (identifier) @attribute))
(field_option
  (identifier) @attribute)
(enum_value_option
  (full_ident
    (identifier) @attribute))
(enum_value_option
  (identifier) @attribute)

; 値に書く、列挙の名前。
(constant
  (full_ident
    (identifier) @constant))

(extend
  (full_ident
    (identifier) @type))

(rpc_name) @function

[
  (message_name)
  (enum_name)
  (service_name)
] @type

(message_or_enum_type
  (identifier) @type)

(enum_field
  (identifier) @constant)

(key_type) @type
(type
  [
    "bool"
    "bytes"
    "double"
    "fixed32"
    "fixed64"
    "float"
    "int32"
    "int64"
    "sfixed32"
    "sfixed64"
    "sint32"
    "sint64"
    "string"
    "uint32"
    "uint64"
  ] @type)

(identifier) @property

[
  "edition"
  "enum"
  "extend"
  "extensions"
  "import"
  "map"
  "max"
  "message"
  "oneof"
  "option"
  "optional"
  "package"
  "public"
  "repeated"
  "required"
  "reserved"
  "returns"
  "rpc"
  "service"
  "stream"
  "syntax"
  "to"
  "weak"
] @keyword
