// 語の切り出し。文法（`grammar.js`）は並べるだけなので、読み方はすべてここで決める。
//
// 言語による違いは `Dialect` で切り替える。構文の表は 1 組だけで、言語ごとの `TSLanguage` は、
// スキャナの `create` だけを替えた写し（`tree_sitter_tokens_init`）。
#include <stddef.h>
#include <string.h>

#include "tree_sitter/alloc.h"
#include "tree_sitter/parser.h"

// `grammar.js` の `externals` と同じ順番。
enum TokenType {
  COMMENT,
  STRING,
  ESCAPE,
  INTERPOLATION,
  NUMBER,
  ANNOTATION,
  DIRECTIVE,
  NAME,
  LEADING,
  CALL,
  GENERIC,
  SCOPE,
  MEMBER,
  METHOD,
  PUNCTUATION,
};

// `src/lib.rs` の定数と同じ順番。
typedef enum { JAVA, KOTLIN, SWIFT, CSHARP, CPP, DART, SQL, DIALECTS } Dialect;

// 前の語によって変わる、次の語の読み方。
enum After {
  AFTER_NONE,
  // `.` の後。名前はメンバー。
  AFTER_DOT,
  // `#include` の後。`<...>` は文字列。
  AFTER_INCLUDE,
  // `#region` などの後。行の残りは文字列。
  AFTER_TITLE,
  // C++ の `::` の後。
  AFTER_SCOPE,
};

// 文字列の中の式の書き方。
enum Mode {
  // 式を書けない。
  MODE_PLAIN,
  // Kotlin・Dart の `$name` と `${...}`。`marks` は `$` の数。
  MODE_DOLLAR,
  // Swift の `\(...)`。`marks` は `#` の数で、`\` と `(` の間にも同じ数が要る。
  MODE_SWIFT,
  // C# の `{...}`。`marks` は波括弧の数。
  MODE_BRACE,
};

// 開いている文字列。
typedef struct {
  uint8_t quote;
  // 引用符の数。
  uint8_t count;
  uint8_t mode;
  uint8_t marks;
  // `\` のエスケープがあるか。
  bool escapes;
  // 行をまたげるか。
  bool multiline;
  // C# の `@"..."` のように、引用符を 2 つ重ねると引用符 1 つを表すか。
  bool doubled;
  // 文字列の中の式にいれば、開いている括弧の数（式の始まりを含む）。文字列の中なら 0。
  uint8_t depth;
} Frame;

#define MAX_FRAMES 32

typedef struct {
  uint8_t after;
  // 前の語から改行を挟んだか、ファイルの始まりか。
  bool at_line_start;
  uint8_t size;
  Frame frames[MAX_FRAMES];
} State;

typedef struct {
  Dialect dialect;
  // 読む語の前に空白があるか。語を読むたびに決まるので、`State` には入れない。
  bool after_space;
  State state;
} Scanner;

static bool is_space(int32_t c) {
  return c == ' ' || (c >= '\t' && c <= '\r') || c == 0xa0 || c == 0x3000 || c == 0xfeff;
}

static bool is_digit(int32_t c) { return c >= '0' && c <= '9'; }

static bool is_name_start(int32_t c) {
  return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c == '_' ||
         (c >= 0x80 && !is_space(c));
}

static bool is_name(int32_t c) { return is_name_start(c) || is_digit(c); }

static bool is_line_end(TSLexer *lexer) { return lexer->lookahead == '\n' || lexer->eof(lexer); }

static void advance(TSLexer *lexer) { lexer->advance(lexer, false); }

static bool accept(TSLexer *lexer, int32_t c) {
  if (lexer->lookahead != c) return false;
  advance(lexer);
  return true;
}

// `c` の続く数だけ読む。`limit` で止める。
static uint8_t accept_run(TSLexer *lexer, int32_t c, uint8_t limit) {
  uint8_t count = 0;
  while (count < limit && accept(lexer, c)) count++;
  return count;
}

static void skip_blanks(TSLexer *lexer) {
  while (is_space(lexer->lookahead) && lexer->lookahead != '\n') advance(lexer);
}

static bool finish(TSLexer *lexer, enum TokenType type) {
  lexer->mark_end(lexer);
  lexer->result_symbol = type;
  return true;
}

static Frame *top(State *state) {
  return state->size > 0 ? &state->frames[state->size - 1] : NULL;
}

// ---- コメント

static bool nests_comments(Dialect dialect) {
  return dialect == KOTLIN || dialect == SWIFT || dialect == DART;
}

// `/*` を読んだ後。閉じていなければ、ファイルの終わりまで。
static bool block_comment(Dialect dialect, TSLexer *lexer) {
  unsigned depth = 1;
  while (depth > 0 && !lexer->eof(lexer)) {
    if (accept(lexer, '*')) {
      if (accept(lexer, '/')) depth--;
    } else if (accept(lexer, '/')) {
      if (nests_comments(dialect) && accept(lexer, '*')) depth++;
    } else {
      advance(lexer);
    }
  }
  return finish(lexer, COMMENT);
}

static bool line_comment(TSLexer *lexer) {
  while (!is_line_end(lexer)) advance(lexer);
  return finish(lexer, COMMENT);
}

// ---- 文字列

// 引用符を読む。3 つ以上続くなら、行をまたぐ書き方（C# だけは 4 つ以上もある）。空の文字列なら
// `is_empty` を立てる。
static uint8_t opening_quotes(Dialect dialect, TSLexer *lexer, int32_t quote, bool *is_empty) {
  advance(lexer);
  lexer->mark_end(lexer);
  *is_empty = false;
  bool has_triple = quote == '"' ? dialect != CPP && dialect != SQL : dialect == DART;
  if (!has_triple || lexer->lookahead != quote) return 1;
  advance(lexer);
  if (lexer->lookahead != quote) {
    lexer->mark_end(lexer);
    *is_empty = true;
    return 1;
  }
  uint8_t count = 2 + accept_run(lexer, quote, dialect == CSHARP ? 253 : 1);
  lexer->mark_end(lexer);
  return count;
}

// 引用符で始まる文字列を開く。前に付く記号は読み終えている。
static bool open_string(Scanner *scanner, TSLexer *lexer, Frame frame) {
  Dialect dialect = scanner->dialect;
  bool is_empty;
  frame.quote = (uint8_t)lexer->lookahead;
  if (frame.doubled) {
    advance(lexer);
    lexer->mark_end(lexer);
    frame.count = 1;
    is_empty = false;
  } else {
    frame.count = opening_quotes(dialect, lexer, lexer->lookahead, &is_empty);
  }
  if (frame.count > 1) {
    frame.multiline = true;
    // Kotlin と C# の `"""` には、エスケープがない。
    if (dialect == KOTLIN || dialect == CSHARP) frame.escapes = false;
  }
  State *state = &scanner->state;
  // 深すぎる入れ子は、中を読まない。
  if (!is_empty && state->size < MAX_FRAMES) state->frames[state->size++] = frame;
  lexer->result_symbol = STRING;
  return true;
}

// `\` を読んだ後の、エスケープの残り。
static void escape_rest(Dialect dialect, TSLexer *lexer) {
  // C++ では、行の終わりの `\` で、文字列が次の行に続く。
  if (dialect != CPP && is_line_end(lexer)) return;
  int32_t kind = lexer->lookahead;
  advance(lexer);
  int digits = kind == 'x' ? 2 : kind == 'u' ? 4 : kind == 'U' ? 8 : 0;
  if (digits > 0 && accept(lexer, '{')) {
    while (is_name(lexer->lookahead)) advance(lexer);
    accept(lexer, '}');
    return;
  }
  for (; digits > 0; digits--) {
    int32_t c = lexer->lookahead;
    if (!is_digit(c) && !(c >= 'a' && c <= 'f') && !(c >= 'A' && c <= 'F')) return;
    advance(lexer);
  }
}

// 文字列の中を、次の区切りまで読む。区切りがすぐにあれば、それを読む。
//
// 区切りかどうかは数文字先まで見て決めるので、`mark_end` を区切りの手前に置いてから進む。
static bool string_part(Scanner *scanner, TSLexer *lexer) {
  State *state = &scanner->state;
  Frame *frame = top(state);
  bool has_content = false;
  lexer->result_symbol = STRING;
  for (;;) {
    lexer->mark_end(lexer);
    if (lexer->eof(lexer)) return has_content;
    int32_t c = lexer->lookahead;
    if (c == '\n' && !frame->multiline) {
      // 閉じ忘れ。次の行には続けない。
      state->size--;
      return has_content;
    }
    if (c == frame->quote) {
      // 1 つで閉じる文字列では、次の引用符は別の文字列の始まり。
      uint8_t count = accept_run(lexer, c, frame->doubled || frame->count > 1 ? 255 : 1);
      if (frame->doubled && count > 1) {
        // 2 つで 1 組。奇数なら、最後の 1 つで閉じる。
        if (count % 2 == 0) {
          has_content = true;
          continue;
        }
      } else if (count < frame->count) {
        has_content = true;
        continue;
      }
      if (frame->mode == MODE_SWIFT) {
        if (accept_run(lexer, '#', frame->marks) < frame->marks) {
          has_content = true;
          continue;
        }
      } else if (scanner->dialect == CSHARP && lexer->lookahead == 'u') {
        // `"..."u8`
        lexer->mark_end(lexer);
        advance(lexer);
        if (accept(lexer, '8') && !is_name(lexer->lookahead)) lexer->mark_end(lexer);
        state->size--;
        return true;
      }
      // `"""` より多く続く引用符は、中身の終わりの引用符。
      lexer->mark_end(lexer);
      state->size--;
      return true;
    }
    if (c == '\\' && (frame->escapes || frame->mode == MODE_SWIFT)) {
      if (has_content) return true;
      advance(lexer);
      if (frame->mode == MODE_SWIFT) {
        if (accept_run(lexer, '#', frame->marks) < frame->marks) {
          has_content = true;
          continue;
        }
        if (accept(lexer, '(')) {
          frame->depth = 1;
          return finish(lexer, INTERPOLATION);
        }
      }
      escape_rest(scanner->dialect, lexer);
      return finish(lexer, ESCAPE);
    }
    if (c == '$' && frame->mode == MODE_DOLLAR) {
      uint8_t count = accept_run(lexer, '$', 255);
      bool is_block = lexer->lookahead == '{';
      if (count < frame->marks || !(is_block || is_name_start(lexer->lookahead))) {
        has_content = true;
        continue;
      }
      if (has_content) return true;
      if (is_block) {
        advance(lexer);
        frame->depth = 1;
        return finish(lexer, INTERPOLATION);
      }
      while (is_name(lexer->lookahead)) advance(lexer);
      return finish(lexer, NAME);
    }
    if (c == '{' && frame->mode == MODE_BRACE) {
      uint8_t count = accept_run(lexer, '{', 255);
      // `{{` は波括弧そのもの。生の文字列では、足りない数の波括弧。
      bool opens = frame->count > 1 ? count >= frame->marks : count % 2 == 1;
      if (!opens) {
        has_content = true;
        continue;
      }
      if (has_content) return true;
      frame->depth = 1;
      return finish(lexer, INTERPOLATION);
    }
    advance(lexer);
    has_content = true;
  }
}

// `'` か `"` で始まる文字列の書き方。
static Frame plain_frame(Dialect dialect) {
  Frame frame = {0};
  frame.escapes = true;
  if (dialect == KOTLIN || dialect == DART) {
    frame.mode = MODE_DOLLAR;
    frame.marks = 1;
  } else if (dialect == SWIFT) {
    frame.mode = MODE_SWIFT;
  }
  return frame;
}

// C++ の `R"区切り(...)区切り"`。`R` は読み終えている。
static bool raw_string(TSLexer *lexer) {
  int32_t delimiter[16];
  unsigned size = 0;
  advance(lexer);
  while (lexer->lookahead != '(' && size < 16 && !is_line_end(lexer)) {
    delimiter[size++] = lexer->lookahead;
    advance(lexer);
  }
  if (!accept(lexer, '(')) return finish(lexer, STRING);
  while (!lexer->eof(lexer)) {
    if (!accept(lexer, ')')) {
      advance(lexer);
      continue;
    }
    unsigned matched = 0;
    while (matched < size && accept(lexer, delimiter[matched])) matched++;
    if (matched == size && accept(lexer, '"')) break;
  }
  return finish(lexer, STRING);
}

// SQL の `'...'`。`''` は引用符 1 つ。
//
// `\'` をエスケープとして読むかは、データベースで違う。後ろが値の終わりに見えるときだけ、閉じる。
static bool sql_string(TSLexer *lexer) {
  advance(lexer);
  while (!lexer->eof(lexer)) {
    if (accept(lexer, '\'')) {
      if (accept(lexer, '\'')) continue;
      break;
    }
    if (accept(lexer, '\\')) {
      if (accept(lexer, '\\')) continue;
      if (accept(lexer, '\'')) {
        int32_t c = lexer->lookahead;
        if (is_space(c) || c == ',' || c == ')' || c == ';' || lexer->eof(lexer)) break;
      }
      continue;
    }
    advance(lexer);
  }
  return finish(lexer, STRING);
}

// ---- 語

static bool number(Dialect dialect, TSLexer *lexer) {
  bool is_hex = false;
  if (accept(lexer, '0') && (lexer->lookahead == 'x' || lexer->lookahead == 'X')) is_hex = true;
  bool has_point = false;
  for (;;) {
    int32_t c = lexer->lookahead;
    if (is_name(c)) {
      advance(lexer);
      bool is_exponent = is_hex ? c == 'p' || c == 'P' : c == 'e' || c == 'E';
      if (is_exponent && (lexer->lookahead == '+' || lexer->lookahead == '-')) {
        lexer->mark_end(lexer);
        advance(lexer);
        if (!is_digit(lexer->lookahead)) break;
      }
      lexer->mark_end(lexer);
    } else if (c == '\'' && dialect == CPP) {
      lexer->mark_end(lexer);
      advance(lexer);
      if (!is_name(lexer->lookahead)) break;
    } else if (c == '.' && !has_point) {
      // `1.max(2)`・`0..<3` の `.` は、数の一部ではない。
      lexer->mark_end(lexer);
      advance(lexer);
      if (!is_digit(lexer->lookahead)) break;
      has_point = true;
    } else {
      lexer->mark_end(lexer);
      break;
    }
  }
  lexer->result_symbol = NUMBER;
  return true;
}

// `<` から、型の引数に見える並びを読み終えられたか。
static bool type_arguments(Dialect dialect, TSLexer *lexer) {
  unsigned depth = 0;
  for (unsigned length = 0; length < 200; length++) {
    int32_t c = lexer->lookahead;
    advance(lexer);
    if (c == '<') {
      depth++;
    } else if (c == '>') {
      if (--depth == 0) return true;
    } else if (c == '&') {
      if (lexer->lookahead == '&') return false;
    } else if (!is_name(c) && c != ' ' && c != ',' && c != '.' && c != '?' && c != '*' &&
               c != ':' && c != '[' && c != ']' && c != '@' &&
               !(dialect == CPP && (c == '(' || c == ')'))) {
      return false;
    }
  }
  return false;
}

// `{` の後が、引数に渡すクロージャに見えるか（`{ $0 }`・`{ x in`）。
static bool swift_closure(TSLexer *lexer) {
  int32_t last[3] = {0, 0, 0};
  while (!is_line_end(lexer)) {
    int32_t c = lexer->lookahead;
    advance(lexer);
    if (c == '$' && is_digit(lexer->lookahead)) return true;
    if (last[0] == ' ' && last[1] == 'i' && last[2] == 'n' && is_space(c)) return true;
    last[0] = last[1];
    last[1] = last[2];
    last[2] = c;
  }
  return last[0] == ' ' && last[1] == 'i' && last[2] == 'n';
}

// 読み終えた名前の種類を、後ろに続くものから決める。
// C++ の `std::string` のように、`::` の後の小文字の名前が型か。後ろに続く `c` で決める。
static bool is_scoped_type(int32_t c) {
  return c == '&' || c == '*' || c == '>' || c == ')' || c == ',' || c == ';' || c == '{' ||
         c == '\n';
}

static bool classify_name(Dialect dialect, TSLexer *lexer, uint8_t after, int32_t first) {
  lexer->mark_end(lexer);
  bool is_member = after == AFTER_DOT;
  enum TokenType name = is_member ? MEMBER : NAME;
  enum TokenType call = is_member ? METHOD : CALL;
  lexer->result_symbol = name;
  // SQL の `INSERT INTO users (id)` は、呼び出しではない。
  if (lexer->lookahead == '(') {
    lexer->result_symbol = call;
    return true;
  }
  if (dialect == SQL) return true;
  if (lexer->lookahead == '<') {
    if (!type_arguments(dialect, lexer)) return true;
    lexer->result_symbol = lexer->lookahead == '(' ? call : is_member ? MEMBER : GENERIC;
    return true;
  }
  skip_blanks(lexer);
  int32_t c = lexer->lookahead;
  if (c == '(') {
    lexer->result_symbol = call;
  } else if (c == '{') {
    if (dialect == KOTLIN) lexer->result_symbol = call;
    if (dialect == SWIFT && swift_closure(lexer)) lexer->result_symbol = call;
  } else if (c == ':' && !is_member) {
    advance(lexer);
    if (lexer->lookahead == ':') lexer->result_symbol = SCOPE;
  } else if (is_name_start(c) && !is_member) {
    lexer->result_symbol = LEADING;
  } else if (c == '=' && dialect == CSHARP && first >= 'A' && first <= 'Z') {
    // `new User { Name = "a" }`・`enum Color { Green = 2 }`
    advance(lexer);
    if (lexer->lookahead != '=' && lexer->lookahead != '>') lexer->result_symbol = MEMBER;
  } else if (after == AFTER_SCOPE && is_scoped_type(c)) {
    lexer->result_symbol = SCOPE;
  }
  return true;
}

// `` ` `` か `"` で囲んだ名前。
static bool quoted_name(Dialect dialect, TSLexer *lexer, uint8_t after) {
  int32_t quote = lexer->lookahead;
  advance(lexer);
  while (!is_line_end(lexer)) {
    if (accept(lexer, quote)) break;
    advance(lexer);
  }
  return classify_name(dialect, lexer, after, quote);
}

// 名前か、名前に見える記号の付いた文字列（`u8"..."`・`r'...'`）。
static bool name(Scanner *scanner, TSLexer *lexer, uint8_t after) {
  Dialect dialect = scanner->dialect;
  // 大文字で始まる名前は、綴りで見分けられる。
  if (after == AFTER_SCOPE && !(lexer->lookahead >= 'a' && lexer->lookahead <= 'z')) {
    after = AFTER_NONE;
  }
  int32_t first = lexer->lookahead;
  char start[3] = {0};
  unsigned length = 0;
  while (is_name(lexer->lookahead) || (lexer->lookahead == '$' && dialect != SQL)) {
    if (length < 3 && lexer->lookahead < 0x80) start[length] = (char)lexer->lookahead;
    length++;
    advance(lexer);
  }
  int32_t quote = lexer->lookahead;
  if (quote == '"' || quote == '\'') {
    if (dialect == CPP && length <= 3) {
      bool is_raw = start[length - 1] == 'R';
      unsigned prefix = is_raw ? length - 1 : length;
      bool is_encoding = prefix == 0 || (prefix == 1 && strchr("LuU", start[0])) ||
                         (prefix == 2 && start[0] == 'u' && start[1] == '8');
      if (is_encoding && is_raw && quote == '"') return raw_string(lexer);
      if (is_encoding && !is_raw) return open_string(scanner, lexer, plain_frame(dialect));
    }
    if (dialect == DART && length == 1 && start[0] == 'r') {
      Frame raw = {0};
      return open_string(scanner, lexer, raw);
    }
    if (dialect == SQL && length == 1 && quote == '\'') return sql_string(lexer);
  }
  return classify_name(dialect, lexer, after, first);
}

// `#` で始まるもの。
static bool hash(Scanner *scanner, TSLexer *lexer, bool at_line_start) {
  Dialect dialect = scanner->dialect;
  State *state = &scanner->state;
  if (dialect == SWIFT) {
    uint8_t marks = accept_run(lexer, '#', 255);
    if (lexer->lookahead == '"') {
      Frame frame = plain_frame(dialect);
      frame.marks = marks;
      return open_string(scanner, lexer, frame);
    }
    if (lexer->lookahead == '/') {
      // `#/.../#` の正規表現。
      lexer->mark_end(lexer);
      advance(lexer);
      while (!lexer->eof(lexer)) {
        if (accept(lexer, '/')) {
          if (accept_run(lexer, '#', marks) == marks) break;
        } else {
          advance(lexer);
        }
      }
      return finish(lexer, STRING);
    }
    lexer->mark_end(lexer);
  } else {
    advance(lexer);
    lexer->mark_end(lexer);
    if (!at_line_start || (dialect != CSHARP && dialect != CPP)) {
      lexer->result_symbol = PUNCTUATION;
      return true;
    }
    skip_blanks(lexer);
  }
  char word[9] = {0};
  unsigned length = 0;
  while (is_name(lexer->lookahead)) {
    if (length < 8 && lexer->lookahead < 0x80) word[length] = (char)lexer->lookahead;
    length++;
    advance(lexer);
  }
  if (length == 0) {
    lexer->result_symbol = PUNCTUATION;
    return true;
  }
  if (dialect != SWIFT) {
    if (strcmp(word, "include") == 0) state->after = AFTER_INCLUDE;
    if (strcmp(word, "region") == 0 || strcmp(word, "endregio") == 0 ||
        strcmp(word, "error") == 0 || strcmp(word, "warning") == 0) {
      state->after = AFTER_TITLE;
    }
  }
  return finish(lexer, DIRECTIVE);
}

// SQL だけにある記号。どれでもなければ `false` で、何も読んでいない。
static bool sql_symbol(TSLexer *lexer, uint8_t after, bool at_line_start, bool after_space,
                       bool *is_done) {
  int32_t c = lexer->lookahead;
  *is_done = true;
  switch (c) {
    case '\'':
      return sql_string(lexer);
    case '"':
    case '`':
      return quoted_name(SQL, lexer, after);
    case '[':
      // SQL Server の `[group name]`。`items[i]` は添字。
      advance(lexer);
      lexer->mark_end(lexer);
      lexer->result_symbol = PUNCTUATION;
      if (!(after_space || at_line_start || after == AFTER_DOT)) return true;
      if (!is_name_start(lexer->lookahead)) return true;
      while (!is_line_end(lexer)) {
        if (accept(lexer, ']')) return finish(lexer, after == AFTER_DOT ? MEMBER : NAME);
        advance(lexer);
      }
      return true;
    case '-':
      advance(lexer);
      if (lexer->lookahead == '-') return line_comment(lexer);
      return finish(lexer, PUNCTUATION);
    case '#':
      // MySQL のコメントか、SQL Server の一時テーブル（`#work`）。
      advance(lexer);
      if (at_line_start || !is_name_start(lexer->lookahead)) return line_comment(lexer);
      while (is_name(lexer->lookahead)) advance(lexer);
      return finish(lexer, NAME);
    case '@':
    case ':':
      // `@total`・`@@identity`・`:id`。`::` は型の変換。
      advance(lexer);
      if (lexer->lookahead == c) {
        advance(lexer);
        if (c == ':') return finish(lexer, PUNCTUATION);
      }
      if (!is_name_start(lexer->lookahead)) return finish(lexer, PUNCTUATION);
      while (is_name(lexer->lookahead)) advance(lexer);
      return finish(lexer, NAME);
    case '$':
      // `$1` と、PostgreSQL の `$$`・`$body$`。`$$` の中身は SQL なので、区切りだけを文字列とする。
      advance(lexer);
      if (is_digit(lexer->lookahead)) {
        while (is_digit(lexer->lookahead)) advance(lexer);
        return finish(lexer, NAME);
      }
      lexer->mark_end(lexer);
      while (is_name(lexer->lookahead)) advance(lexer);
      if (accept(lexer, '$')) return finish(lexer, STRING);
      lexer->result_symbol = PUNCTUATION;
      return true;
    default:
      *is_done = false;
      return false;
  }
}

// `@` か `$` で始まる、C# の文字列。どちらでもなければ、`@name` の名前か記号。
static bool csharp_prefix(Scanner *scanner, TSLexer *lexer, uint8_t after) {
  Frame frame = plain_frame(CSHARP);
  bool is_verbatim = false;
  uint8_t dollars = 0;
  bool has_mark_end = false;
  while (lexer->lookahead == '@' || lexer->lookahead == '$') {
    if (lexer->lookahead == '@') {
      is_verbatim = true;
    } else if (dollars < 255) {
      dollars++;
    }
    advance(lexer);
    if (!has_mark_end) lexer->mark_end(lexer);
    has_mark_end = true;
  }
  if (lexer->lookahead == '"') {
    if (is_verbatim) {
      frame.escapes = false;
      frame.multiline = true;
      frame.doubled = true;
    }
    if (dollars > 0) {
      frame.mode = MODE_BRACE;
      frame.marks = dollars;
    }
    return open_string(scanner, lexer, frame);
  }
  if (is_verbatim && dollars == 0 && is_name_start(lexer->lookahead)) {
    while (is_name(lexer->lookahead)) advance(lexer);
    return classify_name(CSHARP, lexer, after, '@');
  }
  lexer->result_symbol = PUNCTUATION;
  return true;
}

// `@Override`・`@file:JvmName`。
static bool annotation(Dialect dialect, TSLexer *lexer) {
  advance(lexer);
  if (!is_name_start(lexer->lookahead)) return finish(lexer, PUNCTUATION);
  for (;;) {
    while (is_name(lexer->lookahead)) advance(lexer);
    lexer->mark_end(lexer);
    bool continues = lexer->lookahead == '.' || (dialect == KOTLIN && lexer->lookahead == ':');
    if (!continues) break;
    advance(lexer);
    if (!is_name_start(lexer->lookahead)) break;
  }
  lexer->result_symbol = ANNOTATION;
  return true;
}

// `.` の並び。1 つだけなら、次の名前はメンバー（Dart の `..` も）。
static bool dots(Scanner *scanner, TSLexer *lexer) {
  uint8_t count = accept_run(lexer, '.', 3);
  // `.5`。Swift の `pair.0` は、組の要素。
  if (count == 1 && is_digit(lexer->lookahead) && scanner->dialect != SWIFT) {
    return number(scanner->dialect, lexer);
  }
  if (count == 1 || (count == 2 && scanner->dialect == DART)) scanner->state.after = AFTER_DOT;
  return finish(lexer, PUNCTUATION);
}

// 文字列の中の式の括弧を数える。式が終わったら `true`。
static bool closes_interpolation(Frame *frame, int32_t c) {
  if (c == '(' || c == '[' || c == '{') {
    if (frame->depth < 255) frame->depth++;
  } else if (c == ')' || c == ']' || c == '}') {
    if (frame->depth > 1) {
      frame->depth--;
    } else if (c == (frame->mode == MODE_SWIFT ? ')' : '}')) {
      return true;
    }
  }
  return false;
}

static bool punctuation(Scanner *scanner, TSLexer *lexer) {
  Dialect dialect = scanner->dialect;
  Frame *frame = top(&scanner->state);
  int32_t c = lexer->lookahead;
  if (frame != NULL) {
    if (closes_interpolation(frame, c)) {
      accept_run(lexer, c, frame->mode == MODE_BRACE && frame->count > 1 ? frame->marks : 1);
      frame->depth = 0;
      return finish(lexer, INTERPOLATION);
    }
    if (c == ':' && frame->mode == MODE_BRACE && frame->depth == 1) {
      // `{total:N2}` の書式。`::` は名前空間の別名。
      advance(lexer);
      if (accept(lexer, ':')) return finish(lexer, PUNCTUATION);
      while (lexer->lookahead != '}' && lexer->lookahead != '"' && !is_line_end(lexer)) {
        advance(lexer);
      }
      return finish(lexer, STRING);
    }
  }
  advance(lexer);
  if (c == '-' && dialect == CPP && accept(lexer, '>') && !scanner->after_space) {
    // `auto f() -> int` の、戻り値の型ではない。
    scanner->state.after = AFTER_DOT;
  }
  if (c == ':' && accept(lexer, ':')) {
    if (dialect == KOTLIN || dialect == JAVA) scanner->state.after = AFTER_DOT;
    if (dialect == CPP) scanner->state.after = AFTER_SCOPE;
  }
  return finish(lexer, PUNCTUATION);
}

// コードの 1 語を読む。空白は読み飛ばしてあり、ファイルの終わりではない。
static bool code(Scanner *scanner, TSLexer *lexer) {
  Dialect dialect = scanner->dialect;
  State *state = &scanner->state;
  uint8_t after = state->after;
  bool at_line_start = state->at_line_start;
  state->after = AFTER_NONE;
  state->at_line_start = false;
  int32_t c = lexer->lookahead;

  if (after == AFTER_TITLE) {
    while (!is_line_end(lexer)) advance(lexer);
    return finish(lexer, STRING);
  }
  if (after == AFTER_INCLUDE && c == '<') {
    while (!is_line_end(lexer) && !accept(lexer, '>')) advance(lexer);
    return finish(lexer, STRING);
  }
  if (c == '/') {
    advance(lexer);
    if (lexer->lookahead == '/' && dialect != SQL) return line_comment(lexer);
    if (accept(lexer, '*')) return block_comment(dialect, lexer);
    return finish(lexer, PUNCTUATION);
  }
  if (is_digit(c)) return number(dialect, lexer);
  // 書きかけの `u. from users` の `from` は、列ではない。
  if (dialect == SQL && after == AFTER_DOT && scanner->after_space) after = AFTER_NONE;
  if (is_name_start(c)) return name(scanner, lexer, after);
  if (dialect == SQL) {
    bool is_done;
    bool result = sql_symbol(lexer, after, at_line_start, scanner->after_space, &is_done);
    if (is_done) return result;
  }
  switch (c) {
    case '.':
      return dots(scanner, lexer);
    case '#':
      return hash(scanner, lexer, at_line_start);
    case '"':
      return open_string(scanner, lexer, plain_frame(dialect));
    case '\'':
      if (dialect == SWIFT) break;
      if (dialect != DART) {
        // 1 文字。中に式は書けない。
        Frame frame = {0};
        frame.escapes = true;
        return open_string(scanner, lexer, frame);
      }
      return open_string(scanner, lexer, plain_frame(dialect));
    case '`':
      if (dialect == KOTLIN || dialect == SWIFT) return quoted_name(dialect, lexer, after);
      break;
    case '@':
      if (dialect == CSHARP) return csharp_prefix(scanner, lexer, after);
      return annotation(dialect, lexer);
    case '$':
      if (dialect == CSHARP) return csharp_prefix(scanner, lexer, after);
      if (dialect == KOTLIN) {
        // `$$"""` は、`$$` で式を書く文字列。
        advance(lexer);
        lexer->mark_end(lexer);
        uint8_t dollars = 1 + accept_run(lexer, '$', 254);
        if (lexer->lookahead == '"') {
          Frame frame = plain_frame(dialect);
          frame.marks = dollars;
          return open_string(scanner, lexer, frame);
        }
        lexer->result_symbol = PUNCTUATION;
        return true;
      }
      // Swift の `$0`・`$name` と、`$` で始められる名前。
      return name(scanner, lexer, after);
    default:
      break;
  }
  return punctuation(scanner, lexer);
}

static bool scan(Scanner *scanner, TSLexer *lexer) {
  State *state = &scanner->state;
  Frame *frame = top(state);
  scanner->after_space = false;
  if (frame != NULL && frame->depth == 0) {
    if (string_part(scanner, lexer)) return true;
    // 閉じ忘れた文字列をやめたので、続きはコードとして読む。
  }
  for (;;) {
    if (is_space(lexer->lookahead)) {
      if (lexer->lookahead == '\n') {
        state->after = AFTER_NONE;
        state->at_line_start = true;
        // 行をまたげない文字列の中の、書きかけの式。
        while ((frame = top(state)) != NULL && !frame->multiline && frame->depth <= 1) {
          state->size--;
        }
        if (frame != NULL && frame->depth == 0) return string_part(scanner, lexer);
      }
      scanner->after_space = true;
      lexer->advance(lexer, true);
      continue;
    }
    if (lexer->eof(lexer)) return false;
    return code(scanner, lexer);
  }
}

bool tree_sitter_tokens_external_scanner_scan(void *payload, TSLexer *lexer, const bool *valid) {
  (void)valid;
  return scan(payload, lexer);
}

unsigned tree_sitter_tokens_external_scanner_serialize(void *payload, char *buffer) {
  State *state = &((Scanner *)payload)->state;
  unsigned size = offsetof(State, frames) + state->size * sizeof(Frame);
  memcpy(buffer, state, size);
  return size;
}

void tree_sitter_tokens_external_scanner_deserialize(void *payload, const char *buffer,
                                                     unsigned length) {
  State *state = &((Scanner *)payload)->state;
  memset(state, 0, sizeof(State));
  if (length > 0) {
    memcpy(state, buffer, length);
  } else {
    state->at_line_start = true;
  }
}

static void *create(Dialect dialect) {
  Scanner *scanner = ts_calloc(1, sizeof(Scanner));
  scanner->dialect = dialect;
  scanner->state.at_line_start = true;
  return scanner;
}

void *tree_sitter_tokens_external_scanner_create(void) { return create(JAVA); }
static void *create_kotlin(void) { return create(KOTLIN); }
static void *create_swift(void) { return create(SWIFT); }
static void *create_csharp(void) { return create(CSHARP); }
static void *create_cpp(void) { return create(CPP); }
static void *create_dart(void) { return create(DART); }
static void *create_sql(void) { return create(SQL); }

void tree_sitter_tokens_external_scanner_destroy(void *payload) { ts_free(payload); }

const TSLanguage *tree_sitter_tokens(void);

static TSLanguage languages[DIALECTS];

// 言語ごとの `TSLanguage` を作る。1 度だけ呼ぶ（`src/lib.rs` が守る）。
void tree_sitter_tokens_init(void) {
  static void *(*const creators[DIALECTS])(void) = {
      tree_sitter_tokens_external_scanner_create,
      create_kotlin,
      create_swift,
      create_csharp,
      create_cpp,
      create_dart,
      create_sql,
  };
  for (unsigned i = 0; i < DIALECTS; i++) {
    languages[i] = *tree_sitter_tokens();
    languages[i].external_scanner.create = creators[i];
  }
}

const TSLanguage *tree_sitter_tokens_dialect(unsigned dialect) { return &languages[dialect]; }
