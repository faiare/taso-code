// 本文・`<script>` と `<style>` の中身・引用符の中の値を、Blade や HTML の始まりまで読む。
#include <string.h>

#include "tree_sitter/parser.h"

enum { TEXT, RAW_TEXT, DOUBLE_QUOTED, SINGLE_QUOTED, OPEN };

static bool is_letter(int32_t c) {
  return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z');
}

static bool is_space(int32_t c) {
  return c == ' ' || (c >= '\t' && c <= '\r');
}

static void next(TSLexer *lexer) {
  lexer->advance(lexer, false);
}

// 大文字と小文字を区別せずに、続きが `word` か。
static bool follows(TSLexer *lexer, const char *word) {
  for (; *word; word++) {
    if ((lexer->lookahead | 0x20) != *word) return false;
    next(lexer);
  }
  return true;
}

// `</` の続きが `script` か `style` か。
static bool closes_raw(TSLexer *lexer) {
  if ((lexer->lookahead | 0x20) != 's') return false;
  next(lexer);
  return (lexer->lookahead | 0x20) == 'c' ? follows(lexer, "cript") : follows(lexer, "tyle");
}

// 続きが CSS の `@media` などか。Blade にも `@import` などを足せるが、`<style>` では CSS とみなす。
static bool is_css_rule(TSLexer *lexer) {
  static const char rules[] =
      " apply charset container counter font import keyframes layer media namespace page property"
      " supports tailwind ";
  char word[16] = " ";
  size_t length = 1;
  while (is_letter(lexer->lookahead)) {
    if (length == sizeof word - 2) return false;
    word[length++] = (char)lexer->lookahead;
    next(lexer);
  }
  word[length] = ' ';
  return strstr(rules, word) != NULL;
}

// 読んだ範囲は `mark_end` までで、その先は先読みになる。
static bool scan(TSLexer *lexer, int symbol) {
  int32_t quote = symbol == DOUBLE_QUOTED ? '"' : symbol == SINGLE_QUOTED ? '\'' : 0;
  bool found = false;
  bool after_word = false;
  lexer->result_symbol = (TSSymbol)symbol;
  for (;;) {
    lexer->mark_end(lexer);
    int32_t c = lexer->lookahead;
    if (lexer->eof(lexer) || (quote && c == quote)) return found;
    next(lexer);
    if (c == '{') {
      if (lexer->lookahead == '{') return found;
      if (lexer->lookahead == '!') {
        next(lexer);
        if (lexer->lookahead == '!') return found;
      }
    } else if (c == '@') {
      if (lexer->lookahead == '@') {
        // `@@if` は、ディレクティブではなく文字。
        next(lexer);
        while (is_letter(lexer->lookahead)) next(lexer);
      } else if (lexer->lookahead == '{') {
        // `@{{ }}` も、出力ではなく文字。
        while (lexer->lookahead == '{') next(lexer);
      } else if (is_letter(lexer->lookahead) && !after_word) {
        if (symbol != RAW_TEXT || !is_css_rule(lexer)) return found;
      }
    } else if (c == '<' && !quote) {
      if (symbol == TEXT) {
        if (is_letter(lexer->lookahead) || lexer->lookahead == '!' || lexer->lookahead == '?') return found;
        if (lexer->lookahead == '/') {
          next(lexer);
          if (is_letter(lexer->lookahead)) return found;
        }
      } else if (lexer->lookahead == '?') {
        return found;
      } else if (lexer->lookahead == '/') {
        next(lexer);
        if (closes_raw(lexer)) return found;
      }
    }
    after_word = is_letter(c) || (c >= '0' && c <= '9') || c == '_';
    found = true;
  }
}

void *tree_sitter_blade_external_scanner_create(void) { return NULL; }
void tree_sitter_blade_external_scanner_destroy(void *payload) { (void)payload; }
unsigned tree_sitter_blade_external_scanner_serialize(void *payload, char *buffer) {
  (void)payload;
  (void)buffer;
  return 0;
}
void tree_sitter_blade_external_scanner_deserialize(void *payload, const char *buffer, unsigned length) {
  (void)payload;
  (void)buffer;
  (void)length;
}

bool tree_sitter_blade_external_scanner_scan(void *payload, TSLexer *lexer, const bool *valid) {
  (void)payload;
  // 引数の括弧は、名前と同じ行にあるものだけ。
  if (valid[OPEN]) {
    while (lexer->lookahead == ' ' || lexer->lookahead == '\t') lexer->advance(lexer, true);
    if (lexer->lookahead == '(') {
      next(lexer);
      lexer->mark_end(lexer);
      lexer->result_symbol = OPEN;
      return true;
    }
  }
  // 構文エラーから立ち直るときは、すべてが有効になる。本文として読む。
  if (valid[TEXT]) {
    while (is_space(lexer->lookahead)) lexer->advance(lexer, true);
    return scan(lexer, TEXT);
  }
  for (int symbol = RAW_TEXT; symbol <= SINGLE_QUOTED; symbol++) {
    if (valid[symbol]) return scan(lexer, symbol);
  }
  return false;
}
