[
  (type_identifier)
  (predefined_type)
] @type

(nested_type_identifier
  module: (identifier) @type)

(internal_module
  name: (identifier) @type)

(enum_declaration
  name: (identifier) @type)

(enum_body
  name: (property_identifier) @constant)

(enum_assignment
  name: (property_identifier) @constant)

[
  (function_signature
    name: (identifier) @function)
  (method_signature
    name: (property_identifier) @function)
  (abstract_method_signature
    name: (property_identifier) @function)
]

(public_field_definition
  name: [
    (property_identifier)
    (private_property_identifier)
  ] @function
  value: [
    (function_expression)
    (arrow_function)
  ])

[
  "abstract"
  "accessor"
  "any"
  "asserts"
  "declare"
  "enum"
  "global"
  "implements"
  "infer"
  "interface"
  "is"
  "keyof"
  "module"
  "namespace"
  "override"
  "private"
  "protected"
  "public"
  "readonly"
  "satisfies"
  "type"
  (this_type)
] @keyword
