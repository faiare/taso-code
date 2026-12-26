(comment) @comment

(description) @comment

[
  "query"
  "mutation"
  "subscription"
  "fragment"
  "on"
  "schema"
  "extend"
  "scalar"
  "type"
  "interface"
  "union"
  "enum"
  "input"
  "implements"
  "directive"
  "repeatable"
] @keyword

(named_type
  (name) @type)

(scalar_type_definition
  (name) @type)

(object_type_definition
  (name) @type)

(interface_type_definition
  (name) @type)

(union_type_definition
  (name) @type)

(enum_type_definition
  (name) @type)

(input_object_type_definition
  (name) @type)

(object_type_extension
  (name) @type)

(interface_type_extension
  (name) @type)

(enum_type_extension
  (name) @type)

(input_object_type_extension
  (name) @type)

(operation_definition
  (name) @function)

(fragment_name) @function

(field_definition
  (name) @attribute)

(input_value_definition
  (name) @attribute)

(field
  (name) @attribute)

(alias
  (name) @attribute)

(argument
  (name) @attribute)

(object_field
  (name) @attribute)

(directive) @function

(directive_definition
  (name) @function)

(directive_location) @constant

(variable) @constant

(enum_value) @constant

(string_value) @string

[
  (int_value)
  (float_value)
] @number

(boolean_value) @boolean

(null_value) @constant
