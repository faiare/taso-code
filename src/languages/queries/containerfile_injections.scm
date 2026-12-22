; `RUN` ごとに別の文書として読む（まとめると、前の行の終わりと次の行の始まりがつながる）。
((shell_command) @injection.content
  (#set! injection.language "bash"))

((run_instruction
  (heredoc_block
    (heredoc_content) @injection.content))
  (#set! injection.language "bash"))
