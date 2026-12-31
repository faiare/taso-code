// 語の切り出し。文法（`grammar.js`）は並べるだけなので、読み方はすべてここで決める。
//
// 言語による違いは `Dialect` で切り替える。構文の表は 1 組だけで、言語ごとの `TSLanguage` は、
// スキャナの `create` だけを替えた写し（`tree_sitter_tokens_init`）。
#include <limits.h>
#include <stddef.h>
#include <stdlib.h>
#include <string.h>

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
  TYPE,
  MEMBER,
  METHOD,
  PUNCTUATION,
};

// `src/lib.rs` の定数と同じ順番。
typedef enum { JAVA, KOTLIN, SWIFT, CSHARP, CPP, DART, SQL, RUBY, DIALECTS } Dialect;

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
  // Swift の `let`・`var` の後。
  AFTER_BINDING,
  // C++ の `class`・`struct` などの後。名前は型。
  AFTER_TYPE_KEYWORD,
  // C#・Java の `new` の後。後ろに `(` の続く名前は型。
  AFTER_NEW,
  // C# の `[` の後。後ろに `(` の続く、大文字で始まる名前は属性の型。
  AFTER_BRACKET,
  // C# の型に見える語の後。名前はプロパティ。
  AFTER_TYPE,
  // C# の `>`・`?`・`]` の後。型の終わりなら、名前はプロパティ。
  AFTER_TYPE_END,
  // Ruby の値の後。`/` は割り算。Ruby では、`AFTER_NONE` は式の始まる所。
  AFTER_VALUE,
  // Ruby の名前の後。値か、括弧を省いた呼び出し。
  AFTER_WORD,
  // Ruby の `def` の後。名前はメソッド。
  AFTER_DEF,
};

// 開いている文字列。
typedef struct {
  // 閉じる引用符。Ruby では閉じる区切りで、ヒアドキュメントなら 0。
  uint8_t quote;
  // 引用符の数。Ruby では、開いている区切りの数（`%w[a [b]]`）か、ヒアドキュメントの終わりの語の長さ。
  uint8_t count;
  // 文字列の中に式を書く記号の数。0 なら、式を書けない（Swift を除く）。
  // - Kotlin・Dart の `$name` と `${...}` の `$`。
  // - C# の `{...}` の波括弧。
  // - Swift の `\(...)` の、`\` と `(` の間の `#`（引用符の外の `#` と同じ数）。
  // - Ruby では `RubyMarks`。
  uint8_t marks;
  // 文字列の中の式にいれば、開いている括弧の数（式の始まりを含む）。文字列の中なら 0。
  uint8_t depth;
  // 語ごとに直列化するので、言語で使い分けて小さく保つ。
  union {
    struct {
      // `\` のエスケープがあるか。
      bool escapes;
      // C# の `@"..."` のように、引用符を 2 つ重ねると引用符 1 つを表すか。
      bool doubled;
    };
    // Ruby のヒアドキュメントの、終わりの語のハッシュ。
    uint16_t heredoc;
  };
} Frame;

#define MAX_FRAMES 32

// 1 行で始められるヒアドキュメントの数。
#define MAX_HEREDOCS 4

// 語の種類を決めるために、後ろを見る長さの上限。語ごとに行の終わりまで見ると、長い行を読む時間が、
// 長さの二乗で増える。
#define MAX_LOOKAHEAD 1000

typedef struct {
  uint8_t after;
  // 前の語から改行を挟んだか、ファイルの始まりか。
  bool at_line_start;
  uint8_t size;
  // 次の行から中身の始まる、Ruby のヒアドキュメントの数。
  uint8_t pending;
  Frame frames[MAX_FRAMES];
  Frame heredocs[MAX_HEREDOCS];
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

// 綴りを比べるための文字。ASCII でなければ、名前に使えない文字にする。
static char ascii(int32_t c) { return c < 0x80 ? (char)c : '?'; }

static bool is_any(int32_t c, const char *chars) {
  while (*chars && c != *chars) chars++;
  return *chars;
}

static bool is_end(TSLexer *lexer) { return lexer->lookahead == 0 && lexer->eof(lexer); }

static bool is_line_end(TSLexer *lexer) { return lexer->lookahead == '\n' || is_end(lexer); }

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

static void accept_name(TSLexer *lexer) {
  while (is_name(lexer->lookahead)) advance(lexer);
}

// 綴りを比べる語の、最も長いものより長い大きさ。
#define WORD_SIZE 11

// 名前を読み、`word` に始めの `WORD_SIZE - 1` 文字までを入れる。
static void accept_word(TSLexer *lexer, char word[WORD_SIZE]) {
  unsigned length = 0;
  for (; is_name(lexer->lookahead); advance(lexer)) {
    if (length < WORD_SIZE - 1) word[length++] = ascii(lexer->lookahead);
  }
  word[length] = 0;
}

// 同じ行の `c` までを、`limit` 文字まで読む。なければ `false`。
static bool accept_within(TSLexer *lexer, int32_t c, unsigned limit) {
  while (limit-- > 0 && !is_line_end(lexer)) {
    if (accept(lexer, c)) return true;
    advance(lexer);
  }
  return false;
}

// 同じ行の `c` までを読む。なければ、行の終わりまで読む。
static void accept_through(TSLexer *lexer, int32_t c) { accept_within(lexer, c, UINT_MAX); }

static void skip_blanks(TSLexer *lexer) {
  while (is_space(lexer->lookahead) && lexer->lookahead != '\n') advance(lexer);
}

// 最後の `mark_end` までを語にする。
static bool finish_marked(TSLexer *lexer, enum TokenType type) {
  lexer->result_symbol = type;
  return true;
}

// 読んだ所までを語にする。
static bool finish(TSLexer *lexer, enum TokenType type) {
  lexer->mark_end(lexer);
  return finish_marked(lexer, type);
}

static bool finish_line(TSLexer *lexer, enum TokenType type) {
  while (!is_line_end(lexer)) advance(lexer);
  return finish(lexer, type);
}

static Frame *top(State *state) {
  return state->size > 0 ? &state->frames[state->size - 1] : NULL;
}

// 深すぎる入れ子は、中を読まない。
static void push(State *state, Frame frame) {
  if (state->size < MAX_FRAMES) state->frames[state->size++] = frame;
}

// `/*` を読んだ後。閉じていなければ、ファイルの終わりまで。
static bool block_comment(Dialect dialect, TSLexer *lexer) {
  bool nests = dialect == KOTLIN || dialect == SWIFT || dialect == DART;
  unsigned depth = 1;
  while (depth > 0 && !is_end(lexer)) {
    if (accept(lexer, '*')) {
      if (accept(lexer, '/')) depth--;
    } else if (accept(lexer, '/')) {
      if (nests && accept(lexer, '*')) depth++;
    } else {
      advance(lexer);
    }
  }
  return finish(lexer, COMMENT);
}

// ---- 文字列

// 引用符で始まる文字列を開く。前に付く記号は読み終えている。
static bool open_string(Scanner *scanner, TSLexer *lexer, Frame frame) {
  Dialect dialect = scanner->dialect;
  State *state = &scanner->state;
  int32_t quote = lexer->lookahead;
  frame.quote = (uint8_t)quote;
  frame.count = 1;
  advance(lexer);
  finish(lexer, STRING);
  bool has_triple = !frame.doubled && (quote == '"' ? dialect != CPP : dialect == DART);
  if (has_triple && accept(lexer, quote)) {
    // C# だけは、4 つ以上の引用符もある。
    uint8_t rest = accept_run(lexer, quote, dialect == CSHARP ? 253 : 1);
    lexer->mark_end(lexer);
    // 空の文字列。
    if (rest == 0) return true;
    frame.count = 2 + rest;
    // Kotlin と C# の `"""` には、エスケープがない。
    if (dialect == KOTLIN || dialect == CSHARP) frame.escapes = false;
  }
  push(state, frame);
  return true;
}

// 行をまたげるか。
static bool is_multiline(const Frame *frame) { return frame->count > 1 || frame->doubled; }

// `\` を読んだ後の、エスケープの残り。
static bool escape(Dialect dialect, TSLexer *lexer) {
  // C++ では、行の終わりの `\` で、文字列が次の行に続く。
  if (dialect != CPP && is_line_end(lexer)) return finish(lexer, ESCAPE);
  int32_t kind = lexer->lookahead;
  advance(lexer);
  int digits = kind == 'x' ? 2 : kind == 'u' ? 4 : kind == 'U' ? 8 : 0;
  if (digits > 0 && accept(lexer, '{')) {
    accept_name(lexer);
    accept(lexer, '}');
    return finish(lexer, ESCAPE);
  }
  while (digits-- > 0 && (is_digit(lexer->lookahead) || is_any(lexer->lookahead, "abcdefABCDEF"))) {
    advance(lexer);
  }
  return finish(lexer, ESCAPE);
}

// 文字列の中を、次の区切りまで読む。区切りがすぐにあれば、それを読む。
//
// 区切りかどうかは数文字先まで見て決めるので、`mark_end` を区切りの手前に置いてから進む。
// 区切りでなければ、`continue` で中身として読み進める。
static bool string_part(Scanner *scanner, TSLexer *lexer) {
  Dialect dialect = scanner->dialect;
  State *state = &scanner->state;
  Frame *frame = top(state);
  lexer->result_symbol = STRING;
  for (bool has_content = false;; has_content = true) {
    lexer->mark_end(lexer);
    if (is_end(lexer)) return has_content;
    int32_t c = lexer->lookahead;
    if (c == '\n' && !is_multiline(frame)) {
      // 閉じ忘れ。次の行には続けない。
      state->size--;
      return has_content;
    }
    if (c == frame->quote) {
      // 1 つで閉じる文字列では、次の引用符は別の文字列の始まり。`"""` より多く続く引用符は、中身の
      // 終わりの引用符。
      uint8_t count = accept_run(lexer, c, is_multiline(frame) ? 255 : 1);
      // 重ねる書き方では 2 つで 1 組。奇数なら、最後の 1 つで閉じる。
      if (frame->doubled ? count % 2 == 0 : count < frame->count) continue;
      if (dialect == SWIFT && accept_run(lexer, '#', frame->marks) < frame->marks) continue;
      lexer->mark_end(lexer);
      // `"..."u8`
      if (dialect == CSHARP && accept(lexer, 'u') && accept(lexer, '8') &&
          !is_name(lexer->lookahead)) {
        lexer->mark_end(lexer);
      }
      state->size--;
      return true;
    }
    if (c == '\\' && frame->escapes) {
      if (has_content) return true;
      advance(lexer);
      if (dialect == SWIFT) {
        if (accept_run(lexer, '#', frame->marks) < frame->marks) continue;
        if (accept(lexer, '(')) {
          frame->depth = 1;
          return finish(lexer, INTERPOLATION);
        }
      }
      return escape(dialect, lexer);
    }
    if (c == '$' && frame->marks > 0 && (dialect == KOTLIN || dialect == DART)) {
      uint8_t count = accept_run(lexer, c, 255);
      bool is_name_next = is_name_start(lexer->lookahead);
      if (count < frame->marks || !(is_name_next || lexer->lookahead == '{')) continue;
      if (has_content) return true;
      if (is_name_next) {
        accept_name(lexer);
        return finish(lexer, NAME);
      }
      advance(lexer);
      frame->depth = 1;
      return finish(lexer, INTERPOLATION);
    }
    if (c == '{' && frame->marks > 0 && dialect == CSHARP) {
      uint8_t count = accept_run(lexer, c, 255);
      // `{{` は波括弧そのもの。生の文字列では、足りない数の波括弧。
      if (frame->count > 1 ? count < frame->marks : count % 2 == 0) continue;
      if (has_content) return true;
      frame->depth = 1;
      return finish(lexer, INTERPOLATION);
    }
    advance(lexer);
  }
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
  while (!is_end(lexer)) {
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
  while (!is_end(lexer)) {
    if (accept(lexer, '\'')) {
      if (!accept(lexer, '\'')) break;
    } else if (accept(lexer, '\\')) {
      if (accept(lexer, '\\') || !accept(lexer, '\'')) continue;
      if (is_space(lexer->lookahead) || is_any(lexer->lookahead, ",);")) break;
    } else {
      advance(lexer);
    }
  }
  return finish(lexer, STRING);
}

// ---- 語

static bool number(Dialect dialect, TSLexer *lexer) {
  bool is_hex = accept(lexer, '0') && is_any(lexer->lookahead, "xX");
  bool has_point = false;
  for (int32_t last = 0;; advance(lexer)) {
    lexer->mark_end(lexer);
    int32_t c = lexer->lookahead;
    if (!is_name(c)) {
      bool is_sign = is_any(c, "+-") && is_any(last, is_hex ? "pP" : "eE");
      bool is_point = c == '.' && !has_point;
      bool is_separator = c == '\'' && dialect == CPP;
      if (!is_sign && !is_point && !is_separator) break;
      advance(lexer);
      // `1.max(2)`・`0..<3` の `.` は、数の一部ではない。
      if (!(is_separator ? is_name(lexer->lookahead) : is_digit(lexer->lookahead))) break;
      if (is_point) has_point = true;
    }
    last = lexer->lookahead;
  }
  return finish_marked(lexer, NUMBER);
}

// `<` から、型の引数に見える並びを読み終えられたか。
static bool type_arguments(Dialect dialect, TSLexer *lexer) {
  const char *marks = dialect == CPP ? " ,.?*:[]@&()" : " ,.?*:[]@&";
  unsigned depth = 0;
  for (unsigned length = 0; length < 200; length++) {
    int32_t c = lexer->lookahead;
    advance(lexer);
    if (c == '<') {
      depth++;
    } else if (c == '>') {
      if (--depth == 0) return true;
    } else if (!(is_name(c) || is_any(c, marks)) || (c == '&' && lexer->lookahead == '&')) {
      return false;
    }
  }
  return false;
}

// `{` の後が、引数に渡すクロージャに見えるか（`{ $0 }`・`{ x in`）。
static bool swift_closure(TSLexer *lexer) {
  for (unsigned length = 0; length < MAX_LOOKAHEAD && !is_line_end(lexer); length++) {
    if (accept(lexer, '$')) {
      if (is_digit(lexer->lookahead)) return true;
    } else if (accept(lexer, ' ')) {
      if (accept(lexer, 'i') && accept(lexer, 'n') &&
          (is_space(lexer->lookahead) || is_end(lexer))) {
        return true;
      }
    } else {
      advance(lexer);
    }
  }
  return false;
}

// 読み終えた名前の種類を、前の語と後ろに続くものから決める。`first` は名前の最初の文字。
static bool classify_name(Dialect dialect, TSLexer *lexer, uint8_t after, int32_t first) {
  lexer->mark_end(lexer);
  bool is_member = after == AFTER_DOT;
  enum TokenType name = is_member || after == AFTER_TYPE ? MEMBER
                        : after == AFTER_TYPE_KEYWORD    ? TYPE
                                                         : NAME;
  enum TokenType call = is_member ? METHOD : after == AFTER_NEW ? TYPE : CALL;
  if (lexer->lookahead == '(') return finish_marked(lexer, call);
  // SQL の `INSERT INTO users (id)` は、呼び出しではない。
  if (dialect == SQL) return finish_marked(lexer, name);
  if (lexer->lookahead == '<') {
    if (!type_arguments(dialect, lexer)) return finish_marked(lexer, name);
    return finish_marked(lexer, lexer->lookahead == '(' ? call : is_member ? MEMBER : GENERIC);
  }
  skip_blanks(lexer);
  int32_t c = lexer->lookahead;
  if (c == '(' ||
      (c == '{' && (dialect == KOTLIN || (dialect == SWIFT && swift_closure(lexer))))) {
    return finish_marked(lexer, call);
  }
  if (c == '=' && dialect == CSHARP && first >= 'A' && first <= 'Z') {
    // `new User { Name = "a" }`・`enum Color { Green = 2 }`
    advance(lexer);
    return finish_marked(lexer, is_any(lexer->lookahead, "=>") ? name : MEMBER);
  }
  if (is_member) return finish_marked(lexer, MEMBER);
  if (is_name_start(c)) return finish_marked(lexer, LEADING);
  if (accept(lexer, ':')) return finish_marked(lexer, lexer->lookahead == ':' ? SCOPE : name);
  // C++ の `std::string` のように、`::` の後の小文字の名前が型か。
  bool is_scoped_type = after == AFTER_SCOPE && is_any(c, "&*>),;{\n");
  return finish_marked(lexer, is_scoped_type ? SCOPE : name);
}

// `` ` `` か `"` で囲んだ名前。
static bool quoted_name(Dialect dialect, TSLexer *lexer, uint8_t after) {
  int32_t quote = lexer->lookahead;
  advance(lexer);
  accept_through(lexer, quote);
  return classify_name(dialect, lexer, after, quote);
}

static bool is_one_of(const char *word, const char *const words[], unsigned count) {
  for (unsigned i = 0; i < count; i++) {
    if (strcmp(word, words[i]) == 0) return true;
  }
  return false;
}

#define IS_ONE_OF(word, ...)                                                   \
  is_one_of(word, (const char *const[]){__VA_ARGS__},                          \
            sizeof((const char *const[]){__VA_ARGS__}) / sizeof(const char *))

// C# の、型に見える綴りか。組み込みの型は、前方一致で見る。
static bool is_csharp_type(const char *word) {
  static const char *const types[] = {"bool",   "byte", "char",  "decimal", "double", "dynamic",
                                      "float",  "int",  "long",  "nint",    "nuint",  "object",
                                      "sbyte",  "short", "string", "uint",  "ulong",  "ushort"};
  if (word[0] >= 'A' && word[0] <= 'Z') return true;
  if (IS_ONE_OF(word, "interface", "internal", "into")) return false;
  for (unsigned i = 0; i < sizeof(types) / sizeof(*types); i++) {
    if (strncmp(word, types[i], strlen(types[i])) == 0) return true;
  }
  return false;
}

// 後ろに語の続く名前 `word` から、次の語の読み方を決める。
//
// クエリで隣の語を見ると、見えている範囲の色を求めるたびに、ファイル全体の語をたどることになる。
static void after_leading(Scanner *scanner, const char *word) {
  uint8_t *after = &scanner->state.after;
  switch (scanner->dialect) {
    case SWIFT:
      if (IS_ONE_OF(word, "let", "var")) *after = AFTER_BINDING;
      break;
    case CPP:
      if (IS_ONE_OF(word, "class", "concept", "enum", "namespace", "struct", "typename", "union")) {
        *after = AFTER_TYPE_KEYWORD;
      }
      break;
    case JAVA:
      if (strcmp(word, "new") == 0) *after = AFTER_NEW;
      break;
    case CSHARP:
      if (strcmp(word, "new") == 0) {
        *after = AFTER_NEW;
      } else if (is_csharp_type(word)) {
        *after = AFTER_TYPE;
      }
      break;
    default:
      break;
  }
}

// 名前か、名前に見える記号の付いた文字列（`u8"..."`・`r'...'`）。
static bool name(Scanner *scanner, TSLexer *lexer, uint8_t after) {
  Dialect dialect = scanner->dialect;
  int32_t first = lexer->lookahead;
  // 大文字で始まる名前は、綴りで見分けられる。
  if (after == AFTER_SCOPE && !(first >= 'a' && first <= 'z')) after = AFTER_NONE;
  // 綴りを比べるための、始めの文字。
  char start[WORD_SIZE] = {0};
  unsigned length = 0;
  bool has_lower = false;
  bool is_plain = true;
  while (is_name(lexer->lookahead) || (lexer->lookahead == '$' && dialect != SQL)) {
    if (length < WORD_SIZE - 1) start[length] = ascii(lexer->lookahead);
    has_lower |= lexer->lookahead >= 'a' && lexer->lookahead <= 'z';
    is_plain &= lexer->lookahead < 0x80 && lexer->lookahead != '$';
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
      if (is_encoding && !is_raw) return open_string(scanner, lexer, (Frame){.escapes = true});
    }
    if (dialect == DART && length == 1 && first == 'r') {
      return open_string(scanner, lexer, (Frame){0});
    }
    if (dialect == SQL && length == 1 && quote == '\'') return sql_string(lexer);
  }
  bool is_upper = first >= 'A' && first <= 'Z';
  if (after == AFTER_BRACKET && is_upper) after = AFTER_NEW;
  if (after == AFTER_TYPE || after == AFTER_TYPE_END) {
    // `MAX_SIZE` のような綴りは定数。`a ? T : b` の `T` も、プロパティではない。
    bool is_property = after == AFTER_TYPE ? is_plain && (has_lower || length == 1) : has_lower;
    after = is_upper && is_property ? AFTER_TYPE : AFTER_NONE;
  }
  classify_name(dialect, lexer, after, first);
  if (lexer->result_symbol == LEADING) {
    after_leading(scanner, start);
  } else if (lexer->result_symbol == NAME && after == AFTER_BINDING && first >= 'a' &&
             first <= 'z' && strcmp(start, "self") != 0) {
    // `let get = 1` の `get` のような、キーワードと同じ名前の変数を、キーワードにしない種類にする。
    lexer->result_symbol = SCOPE;
  }
  return true;
}

// Swift の `#` で始まるものと、C#・C++ の行の始まりの `#`。
static bool hash(Scanner *scanner, TSLexer *lexer) {
  if (scanner->dialect == SWIFT) {
    uint8_t marks = accept_run(lexer, '#', 255);
    if (lexer->lookahead == '"') {
      return open_string(scanner, lexer, (Frame){.escapes = true, .marks = marks});
    }
    lexer->mark_end(lexer);
    if (accept(lexer, '/')) {
      // `#/.../#` の正規表現。
      while (!is_end(lexer)) {
        if (!accept(lexer, '/')) {
          advance(lexer);
        } else if (accept_run(lexer, '#', marks) == marks) {
          break;
        }
      }
      return finish(lexer, STRING);
    }
  } else {
    advance(lexer);
    lexer->mark_end(lexer);
    skip_blanks(lexer);
  }
  if (!is_name(lexer->lookahead)) return finish_marked(lexer, PUNCTUATION);
  char word[WORD_SIZE];
  accept_word(lexer, word);
  if (scanner->dialect != SWIFT) {
    if (strcmp(word, "include") == 0) scanner->state.after = AFTER_INCLUDE;
    if (strcmp(word, "region") == 0 || strcmp(word, "endregion") == 0 ||
        strcmp(word, "error") == 0 || strcmp(word, "warning") == 0) {
      scanner->state.after = AFTER_TITLE;
    }
  }
  return finish(lexer, DIRECTIVE);
}

// `@` か `$` で始まる、C# の文字列。どちらでもなければ、`@name` の名前か記号。
static bool csharp_prefix(Scanner *scanner, TSLexer *lexer, uint8_t after) {
  bool is_verbatim = false;
  uint8_t dollars = 0;
  for (unsigned length = 0; length < MAX_LOOKAHEAD && is_any(lexer->lookahead, "@$"); length++) {
    if (lexer->lookahead == '@') {
      is_verbatim = true;
    } else if (dollars < 255) {
      dollars++;
    }
    advance(lexer);
    if (length == 0) lexer->mark_end(lexer);
  }
  if (lexer->lookahead == '"') {
    Frame frame = {.marks = dollars, .escapes = !is_verbatim, .doubled = is_verbatim};
    return open_string(scanner, lexer, frame);
  }
  if (is_verbatim && dollars == 0 && is_name_start(lexer->lookahead)) {
    accept_name(lexer);
    return classify_name(CSHARP, lexer, after, '@');
  }
  return finish_marked(lexer, PUNCTUATION);
}

// `@Override`・`@file:JvmName`。
static bool annotation(Dialect dialect, TSLexer *lexer) {
  advance(lexer);
  if (!is_name_start(lexer->lookahead)) return finish(lexer, PUNCTUATION);
  do {
    accept_name(lexer);
    lexer->mark_end(lexer);
  } while ((accept(lexer, '.') || (dialect == KOTLIN && accept(lexer, ':'))) &&
           is_name_start(lexer->lookahead));
  return finish_marked(lexer, ANNOTATION);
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

static bool punctuation(Scanner *scanner, TSLexer *lexer) {
  Dialect dialect = scanner->dialect;
  Frame *frame = top(&scanner->state);
  int32_t c = lexer->lookahead;
  advance(lexer);
  if (frame != NULL) {
    // 文字列の中の式の括弧を数える。
    if (is_any(c, "([{")) {
      if (frame->depth < 255) frame->depth++;
    } else if (is_any(c, ")]}") && frame->depth > 1) {
      frame->depth--;
    } else if (c == (dialect == SWIFT ? ')' : '}')) {
      if (dialect == CSHARP && frame->count > 1) accept_run(lexer, c, frame->marks - 1);
      frame->depth = 0;
      return finish(lexer, INTERPOLATION);
    } else if (c == ':' && lexer->lookahead != ':' && dialect == CSHARP && frame->depth == 1) {
      // `{total:N2}` の書式。`::` は名前空間の別名。
      while (!is_any(lexer->lookahead, "}\"") && !is_line_end(lexer)) advance(lexer);
      return finish(lexer, STRING);
    }
  }
  if (c == '-' && dialect == CPP && accept(lexer, '>') && !scanner->after_space) {
    // `auto f() -> int` の、戻り値の型ではない。
    scanner->state.after = AFTER_DOT;
  }
  if (dialect == CSHARP) {
    if (c == '[') scanner->state.after = AFTER_BRACKET;
    if (is_any(c, ">?]")) scanner->state.after = AFTER_TYPE_END;
  }
  if (c == ':' && accept(lexer, ':')) {
    if (dialect == KOTLIN || dialect == JAVA) scanner->state.after = AFTER_DOT;
    if (dialect == CPP) scanner->state.after = AFTER_SCOPE;
  }
  return finish(lexer, PUNCTUATION);
}

// SQL の記号。
static bool sql_symbol(Scanner *scanner, TSLexer *lexer, uint8_t after, bool at_line_start) {
  int32_t c = lexer->lookahead;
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
      if ((scanner->after_space || at_line_start || after == AFTER_DOT) &&
          is_name_start(lexer->lookahead) && accept_within(lexer, ']', MAX_LOOKAHEAD)) {
        return finish(lexer, after == AFTER_DOT ? MEMBER : NAME);
      }
      return finish_marked(lexer, PUNCTUATION);
    case '-':
      advance(lexer);
      return lexer->lookahead == '-' ? finish_line(lexer, COMMENT) : finish(lexer, PUNCTUATION);
    case '#':
      // MySQL のコメントか、SQL Server の一時テーブル（`#work`）。
      advance(lexer);
      if (at_line_start || !is_name_start(lexer->lookahead)) return finish_line(lexer, COMMENT);
      accept_name(lexer);
      return finish(lexer, NAME);
    case '@':
    case ':':
      // `@total`・`@@identity`・`:id`。`::` は型の変換。
      advance(lexer);
      if (accept(lexer, c) && c == ':') return finish(lexer, PUNCTUATION);
      if (!is_name_start(lexer->lookahead)) return finish(lexer, PUNCTUATION);
      accept_name(lexer);
      return finish(lexer, NAME);
    case '$':
      // `$1` と、PostgreSQL の `$$`・`$body$`。`$$` の中身は SQL なので、区切りだけを文字列とする。
      advance(lexer);
      if (is_digit(lexer->lookahead)) {
        while (is_digit(lexer->lookahead)) advance(lexer);
        return finish(lexer, NAME);
      }
      lexer->mark_end(lexer);
      accept_name(lexer);
      return accept(lexer, '$') ? finish(lexer, STRING) : finish_marked(lexer, PUNCTUATION);
    case '.':
      return dots(scanner, lexer);
    default:
      return punctuation(scanner, lexer);
  }
}

// ---- Ruby

// `Frame.marks` に入れる、Ruby の文字列の性質。
enum RubyMarks {
  // `#{...}` と、色を付けるエスケープを書ける。
  RUBY_INTERPOLATES = 1,
  // 正規表現。閉じた後に `i` などが付く。
  RUBY_REGEX = 2,
  // `<<~` か `<<-` のヒアドキュメント。終わりの行を字下げできる。
  RUBY_INDENTED = 4,
};

// ヒアドキュメントの終わりの語に 1 文字を足す。綴りの代わりに、長さとハッシュを比べる。
static void add_to_heredoc(Frame *frame, int32_t c) {
  frame->count++;
  frame->heredoc = (uint16_t)(frame->heredoc * 40503u + (uint32_t)c);
}

// 開く括弧に対する閉じる括弧。括弧でなければ、同じ文字で閉じる。
static int32_t ruby_closer(int32_t c) {
  return c == '(' ? ')' : c == '[' ? ']' : c == '{' ? '}' : c == '<' ? '>' : c;
}

// 引用符か、% 記法・正規表現の区切りで始まる文字列を開く。
static bool open_ruby_string(Scanner *scanner, TSLexer *lexer, uint8_t marks) {
  uint8_t quote = (uint8_t)ruby_closer(lexer->lookahead);
  push(&scanner->state, (Frame){.quote = quote, .count = 1, .marks = marks});
  advance(lexer);
  return finish(lexer, STRING);
}

// 行の始まりから、ヒアドキュメントの終わりの行を読む。違えば、式やエスケープの手前で止まる。
static bool heredoc_end(TSLexer *lexer, const Frame *frame, bool *has_content) {
  Frame line = {0};
  bool is_indent = frame->marks & RUBY_INDENTED;
  while (!is_line_end(lexer) && !is_any(lexer->lookahead, "\\#\r")) {
    is_indent = is_indent && is_space(lexer->lookahead);
    if (!is_indent) add_to_heredoc(&line, lexer->lookahead);
    advance(lexer);
    *has_content = true;
  }
  return line.count == frame->count && line.heredoc == frame->heredoc &&
         (lexer->lookahead == '\r' || is_line_end(lexer));
}

// 改行の後。予約したヒアドキュメントの中身を、書いた順に読む。
static void open_heredocs(State *state) {
  while (state->pending > 0) push(state, state->heredocs[--state->pending]);
  state->at_line_start = true;
}

// 文字列の中を、次の区切りまで読む。`string_part` の Ruby 版で、どの文字列も行をまたげる。
static bool ruby_string_part(Scanner *scanner, TSLexer *lexer) {
  State *state = &scanner->state;
  Frame *frame = top(state);
  bool is_heredoc = frame->quote == 0;
  bool at_line_start = state->at_line_start;
  state->at_line_start = false;
  state->after = AFTER_NONE;
  lexer->result_symbol = STRING;
  for (bool has_content = false;; has_content = true) {
    lexer->mark_end(lexer);
    if (is_heredoc && at_line_start) {
      if (heredoc_end(lexer, frame, &has_content)) {
        state->size--;
        return finish(lexer, STRING);
      }
      lexer->mark_end(lexer);
    }
    if (is_end(lexer)) return has_content;
    int32_t c = lexer->lookahead;
    at_line_start = c == '\n';
    if (c == '\\') {
      bool is_escape = frame->marks & RUBY_INTERPOLATES;
      if (is_escape && has_content) return true;
      advance(lexer);
      if (is_escape) return escape(RUBY, lexer);
      if (!is_line_end(lexer)) advance(lexer);
      continue;
    }
    // `%r#...#` の `#` は、閉じる区切り。
    if (c == '#' && (frame->marks & RUBY_INTERPOLATES) && frame->quote != '#') {
      advance(lexer);
      int32_t sigil = lexer->lookahead;
      if (sigil == frame->quote || !is_any(sigil, "{@$")) continue;
      advance(lexer);
      if (sigil == '@') accept(lexer, '@');
      // `#@name`・`#$name` は、波括弧のない式。
      if (sigil != '{' && !is_name_start(lexer->lookahead)) continue;
      if (has_content) return true;
      if (sigil == '{') {
        frame->depth = 1;
        return finish(lexer, INTERPOLATION);
      }
      accept_name(lexer);
      return finish(lexer, sigil == '@' ? MEMBER : NAME);
    }
    advance(lexer);
    if (at_line_start && state->pending > 0) {
      // この文字列より前に書いたヒアドキュメントの中身が、文字列の途中に入る。
      open_heredocs(state);
      return finish(lexer, STRING);
    }
    if (is_heredoc) continue;
    if (c == frame->quote) {
      if (--frame->count > 0) continue;
      if (frame->marks & RUBY_REGEX) accept_name(lexer);
      state->size--;
      state->after = AFTER_VALUE;
      return finish(lexer, STRING);
    }
    // `%w[a [b] c]` のように、対になる括弧は中にも書ける。
    if (ruby_closer(c) == frame->quote && frame->count < 255) frame->count++;
  }
}

// 演算子にも文字列などの始まりにもなる記号が、始まりか。`next` は記号の次の文字。
//
// 名前の後では、`puts /a/` のように、前にだけ空白があるときに始まりとする（Ruby の警告と同じ考え方）。
static bool opens_ruby_literal(const Scanner *scanner, uint8_t after, int32_t next) {
  if (after == AFTER_WORD) return scanner->after_space && !is_space(next) && next != '=';
  return after == AFTER_NONE;
}

// `/`。
static bool ruby_slash(Scanner *scanner, TSLexer *lexer, uint8_t after) {
  advance(lexer);
  lexer->mark_end(lexer);
  // 名前の後では、割り算を取り違えて後ろをすべて文字列にしないよう、同じ行で閉じるものに限る。
  if (!opens_ruby_literal(scanner, after, lexer->lookahead) ||
      (after == AFTER_WORD && !accept_within(lexer, '/', MAX_LOOKAHEAD))) {
    return finish_marked(lexer, PUNCTUATION);
  }
  push(&scanner->state,
       (Frame){.quote = '/', .count = 1, .marks = RUBY_INTERPOLATES | RUBY_REGEX});
  return finish_marked(lexer, STRING);
}

// `%w[...]`・`%(...)` など。
static bool ruby_percent(Scanner *scanner, TSLexer *lexer, uint8_t after) {
  advance(lexer);
  lexer->mark_end(lexer);
  if (!opens_ruby_literal(scanner, after, lexer->lookahead)) {
    return finish_marked(lexer, PUNCTUATION);
  }
  int32_t kind = lexer->lookahead;
  bool has_kind = is_any(kind, "wWiIqQrsx");
  if (has_kind) advance(lexer);
  int32_t open = lexer->lookahead;
  // 名前の後の `%-` などは、演算子にする。
  bool is_sure = has_kind || after == AFTER_NONE;
  if (is_sure ? is_name(open) || is_space(open) || is_end(lexer) : !is_any(open, "([{<|!/")) {
    return finish_marked(lexer, PUNCTUATION);
  }
  uint8_t marks = is_any(kind, "wiqs") ? 0 : RUBY_INTERPOLATES;
  return open_ruby_string(scanner, lexer, kind == 'r' ? marks | RUBY_REGEX : marks);
}

// `<`。`<<~SQL` なら、次の行からの中身を予約する。
static bool ruby_less(Scanner *scanner, TSLexer *lexer, uint8_t after) {
  State *state = &scanner->state;
  advance(lexer);
  lexer->mark_end(lexer);
  if (!accept(lexer, '<') || !opens_ruby_literal(scanner, after, lexer->lookahead)) {
    return finish_marked(lexer, PUNCTUATION);
  }
  Frame frame = {.marks = RUBY_INTERPOLATES};
  if (accept(lexer, '~') || accept(lexer, '-')) frame.marks |= RUBY_INDENTED;
  int32_t quote = is_any(lexer->lookahead, "'\"`") ? lexer->lookahead : 0;
  if (quote != 0) {
    advance(lexer);
    if (quote == '\'') frame.marks &= ~RUBY_INTERPOLATES;
  } else if (!is_name_start(lexer->lookahead) ||
             (after == AFTER_WORD && !(frame.marks & RUBY_INDENTED) && lexer->lookahead >= 'a' &&
              lexer->lookahead <= 'z')) {
    // `a <<b` は、多くが配列への追加。
    return finish_marked(lexer, PUNCTUATION);
  }
  while (quote != 0 ? lexer->lookahead != quote && !is_line_end(lexer)
                    : is_name(lexer->lookahead)) {
    add_to_heredoc(&frame, lexer->lookahead);
    advance(lexer);
  }
  if (quote != 0 && !accept(lexer, quote)) return finish_marked(lexer, PUNCTUATION);
  if (state->pending < MAX_HEREDOCS) state->heredocs[state->pending++] = frame;
  state->after = AFTER_VALUE;
  return finish(lexer, STRING);
}

// `:name`・`:"..."`・`:+`・`::`・`:`。
static bool ruby_colon(Scanner *scanner, TSLexer *lexer, uint8_t after) {
  advance(lexer);
  lexer->mark_end(lexer);
  if (accept(lexer, ':')) return finish(lexer, PUNCTUATION);
  // `key:value` と `a ? "b":c`。
  if (after == AFTER_VALUE && !scanner->after_space) return finish_marked(lexer, PUNCTUATION);
  int32_t c = lexer->lookahead;
  if (c == '"' || c == '\'') {
    return open_ruby_string(scanner, lexer, c == '"' ? RUBY_INTERPOLATES : 0);
  }
  accept_run(lexer, '@', 2);
  // `:$name`・`:$0`
  if (accept(lexer, '$') ? is_name(lexer->lookahead) : is_name_start(lexer->lookahead)) {
    accept_name(lexer);
    lexer->mark_end(lexer);
    // `:name?`・`:name=`。`:a=>1` と `:a==b` の `=` は含めない。
    if (is_any(lexer->lookahead, "?!=")) {
      advance(lexer);
      if (!is_any(lexer->lookahead, "=>~")) lexer->mark_end(lexer);
    }
  } else if (accept(lexer, '[')) {
    if (!accept(lexer, ']')) return finish_marked(lexer, PUNCTUATION);
    accept(lexer, '=');
    lexer->mark_end(lexer);
  } else {
    unsigned length = 0;
    for (; length < 3 && is_any(lexer->lookahead, "+-*/<=>!~%&|^`"); length++) advance(lexer);
    if (length == 0) return finish_marked(lexer, PUNCTUATION);
    // `:-@`
    if (length == 1 && is_any(c, "+-!~")) accept(lexer, '@');
    lexer->mark_end(lexer);
  }
  scanner->state.after = AFTER_VALUE;
  return finish_marked(lexer, DIRECTIVE);
}

// `?a`・`?\n`・`?\C-a` の 1 文字。ほかは条件の `?`。
static bool ruby_question(Scanner *scanner, TSLexer *lexer, uint8_t after) {
  advance(lexer);
  lexer->mark_end(lexer);
  int32_t c = lexer->lookahead;
  // 名前の後の引用符は、`a ?"b":"c"` の文字列。
  if (!opens_ruby_literal(scanner, after, c) || is_space(c) || is_end(lexer) ||
      (after == AFTER_WORD && is_any(c, "\"'"))) {
    return finish_marked(lexer, PUNCTUATION);
  }
  while (accept(lexer, '\\') && is_any(lexer->lookahead, "CM")) {
    advance(lexer);
    accept(lexer, '-');
  }
  advance(lexer);
  // `?\u0041`
  if (c == '\\') accept_name(lexer);
  if (is_name(lexer->lookahead)) return finish_marked(lexer, PUNCTUATION);
  scanner->state.after = AFTER_VALUE;
  return finish(lexer, STRING);
}

// 後ろに式の始まるキーワードか。名前の後にあっても、引数ではない。
static bool precedes_ruby_expression(const char *word) {
  static const char *const words[] = {"and", "do",     "else", "elsif",  "if",    "in",   "not",
                                      "or",  "rescue", "then", "return", "unless", "until", "when",
                                      "while"};
  for (unsigned i = 0; i < sizeof(words) / sizeof(*words); i++) {
    if (strcmp(word, words[i]) == 0) return true;
  }
  return false;
}

// 名前の後ろが、括弧のない引数（`puts "a"`・`attr_reader :name`）かブロックか。
static bool has_ruby_arguments(TSLexer *lexer, bool is_member) {
  bool has_space = is_space(lexer->lookahead);
  skip_blanks(lexer);
  int32_t c = lexer->lookahead;
  if (c == '{') return true;
  if (!has_space) return false;
  if (is_name_start(c)) {
    char word[WORD_SIZE];
    accept_word(lexer, word);
    return strcmp(word, "do") == 0 ||
           (strcmp(word, "end") != 0 && !precedes_ruby_expression(word));
  }
  if (is_member) return is_any(c, "\"'");
  if (accept(lexer, ':')) return !is_space(lexer->lookahead) && lexer->lookahead != ':';
  return is_any(c, "\"'@$") || is_digit(c);
}

static bool ruby_name(Scanner *scanner, TSLexer *lexer, uint8_t after, bool at_line_start) {
  State *state = &scanner->state;
  int32_t first = lexer->lookahead;
  bool is_first_column = first == '_' && at_line_start && lexer->get_column(lexer) == 0;
  char word[WORD_SIZE];
  accept_word(lexer, word);
  lexer->mark_end(lexer);
  if (is_first_column && strcmp(word, "__END__") == 0 && is_line_end(lexer)) {
    // 後ろはすべてデータ。
    while (!is_end(lexer)) advance(lexer);
    return finish(lexer, COMMENT);
  }
  bool is_member = after == AFTER_DOT;
  bool is_constant = first >= 'A' && first <= 'Z';
  state->after = is_constant ? AFTER_VALUE : AFTER_WORD;
  if (is_any(lexer->lookahead, "?!")) {
    advance(lexer);
    // `a != b`。
    if (lexer->lookahead == '=') return finish_marked(lexer, is_member ? MEMBER : NAME);
    lexer->mark_end(lexer);
  }
  if (after == AFTER_DEF) {
    if (lexer->lookahead == '.') {
      // `def self.name`
      state->after = AFTER_DEF;
      return finish_marked(lexer, NAME);
    }
    // `def name=(value)`
    accept(lexer, '=');
    return finish(lexer, METHOD);
  }
  if (lexer->lookahead == '(') return finish_marked(lexer, is_member ? METHOD : CALL);
  if (!is_member && accept(lexer, ':')) {
    if (lexer->lookahead == ':') return finish_marked(lexer, NAME);
    // `name: value`。`if: :ready?` のように、キーワードでもよい。
    state->after = AFTER_VALUE;
    return finish_marked(lexer, MEMBER);
  }
  if (!is_member && strcmp(word, "def") == 0) {
    state->after = AFTER_DEF;
    return finish_marked(lexer, NAME);
  }
  if (!is_member && precedes_ruby_expression(word)) {
    state->after = AFTER_NONE;
    return finish_marked(lexer, NAME);
  }
  if (!is_constant && has_ruby_arguments(lexer, is_member)) {
    return finish_marked(lexer, is_member ? METHOD : CALL);
  }
  return finish_marked(lexer, is_member ? MEMBER : NAME);
}

// 行の始まりの `=begin` から、`=end` の行まで。
static bool ruby_block_comment(TSLexer *lexer) {
  advance(lexer);
  lexer->mark_end(lexer);
  char word[WORD_SIZE];
  accept_word(lexer, word);
  if (strcmp(word, "begin") != 0) return finish_marked(lexer, PUNCTUATION);
  while (!is_end(lexer)) {
    if (!accept(lexer, '\n')) {
      advance(lexer);
    } else if (accept(lexer, '=')) {
      accept_word(lexer, word);
      if (strcmp(word, "end") == 0) return finish_line(lexer, COMMENT);
    }
  }
  return finish(lexer, COMMENT);
}

// Ruby のコードの 1 語。
static bool ruby_code(Scanner *scanner, TSLexer *lexer, uint8_t after, bool at_line_start) {
  State *state = &scanner->state;
  int32_t c = lexer->lookahead;
  if (is_digit(c)) {
    state->after = AFTER_VALUE;
    return number(RUBY, lexer);
  }
  if (is_name_start(c)) return ruby_name(scanner, lexer, after, at_line_start);
  if (after == AFTER_DEF && c != '.' && c != '(') {
    // `def ==(other)`・`def [](index)`・`def -@`
    unsigned length = 0;
    for (; length < 4 && is_any(lexer->lookahead, "+-*/<=>!~%&|^[]@`"); length++) advance(lexer);
    if (length > 0) return finish(lexer, METHOD);
  }
  switch (c) {
    case '#':
      return finish_line(lexer, COMMENT);
    case '"':
    case '`':
      return open_ruby_string(scanner, lexer, RUBY_INTERPOLATES);
    case '\'':
      return open_ruby_string(scanner, lexer, 0);
    case '/':
      return ruby_slash(scanner, lexer, after);
    case '%':
      return ruby_percent(scanner, lexer, after);
    case '<':
      return ruby_less(scanner, lexer, after);
    case ':':
      return ruby_colon(scanner, lexer, after);
    case '?':
      return ruby_question(scanner, lexer, after);
    case '=':
      if (at_line_start && lexer->get_column(lexer) == 0) return ruby_block_comment(lexer);
      break;
    case '.':
      if (after == AFTER_DEF) {
        state->after = AFTER_DEF;
        advance(lexer);
        return finish(lexer, PUNCTUATION);
      }
      return dots(scanner, lexer);
    case '@':
    case '$':
      // `@name`・`@@name`・`$name`・`$1`・`$!`
      advance(lexer);
      accept(lexer, '@');
      state->after = AFTER_VALUE;
      if (is_name(lexer->lookahead)) {
        accept_name(lexer);
      } else if (c == '$' && !is_space(lexer->lookahead) && !is_end(lexer)) {
        advance(lexer);
      }
      return finish(lexer, c == '@' ? MEMBER : NAME);
    case '\\':
      // 行の終わりの `\` で、式が次の行に続く。
      advance(lexer);
      if (state->pending == 0 && accept(lexer, '\n')) state->after = after;
      return finish(lexer, PUNCTUATION);
    default:
      break;
  }
  if (is_any(c, ")]}")) state->after = AFTER_VALUE;
  return punctuation(scanner, lexer);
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

  if (dialect == RUBY) return ruby_code(scanner, lexer, after, at_line_start);
  if (after == AFTER_TITLE) return finish_line(lexer, STRING);
  if (after == AFTER_INCLUDE && c == '<') {
    accept_through(lexer, '>');
    return finish(lexer, STRING);
  }
  if (accept(lexer, '/')) {
    if (lexer->lookahead == '/' && dialect != SQL) return finish_line(lexer, COMMENT);
    return accept(lexer, '*') ? block_comment(dialect, lexer) : finish(lexer, PUNCTUATION);
  }
  if (is_digit(c)) return number(dialect, lexer);
  // 書きかけの `u. from users` の `from` は、列ではない。
  if (dialect == SQL && after == AFTER_DOT && scanner->after_space) after = AFTER_NONE;
  if (is_name_start(c)) return name(scanner, lexer, after);
  if (dialect == SQL) return sql_symbol(scanner, lexer, after, at_line_start);

  Frame frame = {.escapes = true, .marks = dialect == KOTLIN || dialect == DART};
  switch (c) {
    case '.':
      return dots(scanner, lexer);
    case '#':
      if (dialect == SWIFT || (at_line_start && (dialect == CSHARP || dialect == CPP))) {
        return hash(scanner, lexer);
      }
      break;
    case '\'':
      if (dialect == SWIFT) break;
      // 1 文字。中に式は書けない。
      if (dialect == KOTLIN) frame.marks = 0;
      return open_string(scanner, lexer, frame);
    case '"':
      return open_string(scanner, lexer, frame);
    case '`':
      if (dialect == KOTLIN || dialect == SWIFT) return quoted_name(dialect, lexer, after);
      break;
    case '@':
      if (dialect == CSHARP) return csharp_prefix(scanner, lexer, after);
      return annotation(dialect, lexer);
    case '$':
      if (dialect == CSHARP) return csharp_prefix(scanner, lexer, after);
      // Swift の `$0`・`$name` と、`$` で始められる名前。
      if (dialect != KOTLIN) return name(scanner, lexer, after);
      // `$$"""` は、`$$` で式を書く文字列。
      advance(lexer);
      lexer->mark_end(lexer);
      frame.marks = 1 + accept_run(lexer, c, 254);
      if (lexer->lookahead == '"') return open_string(scanner, lexer, frame);
      return finish_marked(lexer, PUNCTUATION);
    default:
      break;
  }
  return punctuation(scanner, lexer);
}

bool tree_sitter_tokens_external_scanner_scan(void *payload, TSLexer *lexer, const bool *valid) {
  (void)valid;
  Scanner *scanner = payload;
  State *state = &scanner->state;
  Frame *frame = top(state);
  bool is_ruby = scanner->dialect == RUBY;
  // 閉じ忘れた文字列をやめたときは、続きをコードとして読む。
  if (frame != NULL && frame->depth == 0 &&
      (is_ruby ? ruby_string_part(scanner, lexer) : string_part(scanner, lexer))) {
    return true;
  }
  scanner->after_space = false;
  while (is_space(lexer->lookahead)) {
    if (lexer->lookahead == '\n') {
      // C# の属性は、前の行にも書く（`[Key]` の次の行の `Name`）。
      if (state->after != AFTER_BRACKET && state->after != AFTER_TYPE_END) {
        state->after = AFTER_NONE;
      }
      state->at_line_start = true;
      // 行をまたげない文字列の中の、書きかけの式。
      while (!is_ruby && (frame = top(state)) != NULL && !is_multiline(frame) && frame->depth <= 1) {
        state->size--;
      }
      if (!is_ruby && frame != NULL && frame->depth == 0) return string_part(scanner, lexer);
      if (state->pending > 0) {
        lexer->advance(lexer, true);
        open_heredocs(state);
        return ruby_string_part(scanner, lexer);
      }
    }
    scanner->after_space = true;
    lexer->advance(lexer, true);
  }
  return !is_end(lexer) && code(scanner, lexer);
}

unsigned tree_sitter_tokens_external_scanner_serialize(void *payload, char *buffer) {
  State *state = &((Scanner *)payload)->state;
  unsigned size = offsetof(State, frames) + state->size * sizeof(Frame);
  unsigned pending = state->pending * sizeof(Frame);
  memcpy(buffer, state, size);
  memcpy(buffer + size, state->heredocs, pending);
  return size + pending;
}

void tree_sitter_tokens_external_scanner_deserialize(void *payload, const char *buffer,
                                                     unsigned length) {
  State *state = &((Scanner *)payload)->state;
  // ファイルの始まり。
  if (length == 0) *state = (State){.at_line_start = true};
  if (length > 0) {
    memcpy(state, buffer, offsetof(State, frames));
    unsigned size = state->size * sizeof(Frame);
    memcpy(state->frames, buffer + offsetof(State, frames), size);
    memcpy(state->heredocs, buffer + offsetof(State, frames) + size,
           state->pending * sizeof(Frame));
  }
}

static void *create(Dialect dialect) {
  Scanner *scanner = calloc(1, sizeof(Scanner));
  scanner->dialect = dialect;
  return scanner;
}

void *tree_sitter_tokens_external_scanner_create(void) { return create(JAVA); }
static void *create_kotlin(void) { return create(KOTLIN); }
static void *create_swift(void) { return create(SWIFT); }
static void *create_csharp(void) { return create(CSHARP); }
static void *create_cpp(void) { return create(CPP); }
static void *create_dart(void) { return create(DART); }
static void *create_sql(void) { return create(SQL); }
static void *create_ruby(void) { return create(RUBY); }

void tree_sitter_tokens_external_scanner_destroy(void *payload) { free(payload); }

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
      create_ruby,
  };
  for (unsigned i = 0; i < DIALECTS; i++) {
    languages[i] = *tree_sitter_tokens();
    languages[i].external_scanner.create = creators[i];
  }
}

const TSLanguage *tree_sitter_tokens_dialect(unsigned dialect) { return &languages[dialect]; }
