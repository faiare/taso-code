(comment) @comment

(table
  [
    (bare_key) @type
    (quoted_key) @type
    (dotted_key
      [
        (bare_key)
        (quoted_key)
      ] @type)
  ])

(table_array_element
  [
    (bare_key) @type
    (quoted_key) @type
    (dotted_key
      [
        (bare_key)
        (quoted_key)
      ] @type)
  ])

[
  (bare_key)
  (quoted_key)
] @property

(string) @string

[
  (integer)
  (float)
  (offset_date_time)
  (local_date_time)
  (local_date)
  (local_time)
] @number

(boolean) @boolean
