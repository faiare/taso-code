(comment) @comment

[
  "FROM"
  "AS"
  "RUN"
  "CMD"
  "LABEL"
  "EXPOSE"
  "ENV"
  "ADD"
  "COPY"
  "ENTRYPOINT"
  "VOLUME"
  "USER"
  "WORKDIR"
  "ARG"
  "ONBUILD"
  "STOPSIGNAL"
  "HEALTHCHECK"
  "SHELL"
  "MAINTAINER"
  "CROSS_BUILD"
] @keyword

(image_name) @type

(image_tag) @string

(image_digest) @string

(image_alias) @type

[
  (double_quoted_string)
  (single_quoted_string)
  (json_string)
] @string

(arg_pair
  name: (unquoted_string) @attribute)

(env_pair
  name: (unquoted_string) @attribute)

(label_pair
  key: (_) @attribute)

(param) @attribute

(mount_param) @attribute

(expose_port) @number

(variable) @constant

(escape_sequence) @string.escape

[
  (heredoc_marker)
  (heredoc_end)
] @keyword

(heredoc_block) @string
