(Comment) @comment

(STag
  (Name) @tag)

(ETag
  (Name) @tag)

(EmptyElemTag
  (Name) @tag)

(Attribute
  (Name) @attribute)

(AttValue) @string

[
  "xml"
  "DOCTYPE"
  "ELEMENT"
  "ATTLIST"
  "ENTITY"
  "NOTATION"
  "PUBLIC"
  "SYSTEM"
] @keyword

[
  "version"
  "encoding"
  "standalone"
] @attribute

[
  (VersionNum)
  (EncName)
  (PubidLiteral)
  (SystemLiteral)
  (EntityValue)
] @string

[
  "yes"
  "no"
] @boolean

(doctypedecl
  (Name) @type)

(PITarget) @keyword

[
  (EntityRef)
  (CharRef)
  (PEReference)
] @constant

(CData) @text.literal

[
  "<?"
  "?>"
  "<!"
  "<"
  ">"
  "</"
  "/>"
] @punctuation.bracket
