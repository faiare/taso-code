// 構文木を作らずに、語だけを先頭から順に読む。`tree_sitter` の字句解析器の代わりに、`scanner.c` を動かす。
#include "tree_sitter/parser.h"

const TSLanguage *tree_sitter_tokens_dialect(unsigned dialect);

typedef struct {
  // `scanner.c` には、この先頭へのポインタを渡す。
  TSLexer lexer;
  const uint8_t *source;
  uint32_t length;
  // `lookahead` の位置と、そのバイト数。
  uint32_t position;
  uint32_t width;
  uint32_t start;
  uint32_t end;
} Stream;

// `position` の文字を読む。本文は、正しい UTF-8 に限る。
static void decode(Stream *stream) {
  if (stream->position >= stream->length) {
    stream->lexer.lookahead = 0;
    stream->width = 0;
    return;
  }
  const uint8_t *bytes = stream->source + stream->position;
  uint8_t first = bytes[0];
  stream->width = first < 0x80 ? 1 : first < 0xe0 ? 2 : first < 0xf0 ? 3 : 4;
  int32_t c = stream->width == 1 ? first : first & (0x7f >> stream->width);
  for (uint32_t i = 1; i < stream->width; i++) c = c << 6 | (bytes[i] & 0x3f);
  stream->lexer.lookahead = c;
}

static void advance(TSLexer *lexer, bool skips) {
  Stream *stream = (Stream *)lexer;
  stream->position += stream->width;
  if (skips) stream->start = stream->position;
  decode(stream);
}

static void mark_end(TSLexer *lexer) {
  Stream *stream = (Stream *)lexer;
  stream->end = stream->position;
}

static bool eof(const TSLexer *lexer) {
  const Stream *stream = (const Stream *)lexer;
  return stream->position >= stream->length;
}

// 語ごとに `emit` を呼ぶ。`type` は、`scanner.c` の `TokenType`。
//
// `get_column` は用意していないので、それを使う方言（Ruby）は読めない。
void tree_sitter_tokens_read(unsigned dialect, const uint8_t *source, uint32_t length,
                             void *context,
                             void (*emit)(void *context, uint32_t type, uint32_t start,
                                          uint32_t end)) {
  const TSLanguage *language = tree_sitter_tokens_dialect(dialect);
  void *scanner = language->external_scanner.create();
  language->external_scanner.deserialize(scanner, NULL, 0);
  Stream stream = {
      .lexer = {.advance = advance, .mark_end = mark_end, .eof = eof},
      .source = source,
      .length = length,
  };
  decode(&stream);
  while (language->external_scanner.scan(scanner, &stream.lexer, NULL) &&
         stream.end > stream.start) {
    emit(context, stream.lexer.result_symbol, stream.start, stream.end);
    // 語の種類を決めるために、語より先まで読んでいることがある。
    stream.position = stream.start = stream.end;
    decode(&stream);
  }
  language->external_scanner.destroy(scanner);
}
