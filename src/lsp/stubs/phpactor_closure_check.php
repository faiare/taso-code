<?php

// テスト用。引数の起動スクリプトで Phpactor を動かし、クロージャの中の変数を尋ねた後も、
// 外の変数から呼ぶメソッドの定義に答えることを確かめる。

$source = <<<'PHP'
<?php
final class Sample
{
    public function run(Sample $outer): void
    {
        $outer->target();
        array_map(function ($inner) {
            return $inner;
        }, []);
    }

    public function target(): void
    {
    }
}
PHP;
$root = __DIR__;
$uri = 'file://' . $root . '/Sample.php';
file_put_contents($root . '/Sample.php', $source);

$server = proc_open(
    [PHP_BINARY, $argv[1], 'language-server'],
    [['pipe', 'r'], ['pipe', 'w'], ['file', $root . '/stderr', 'w']],
    $pipes,
    $root,
    ['XDG_CACHE_HOME' => $root . '/cache', 'XDG_CONFIG_HOME' => $root . '/config'] + getenv()
);
$send = function (array $message) use ($pipes): void {
    $body = json_encode(['jsonrpc' => '2.0'] + $message);
    fwrite($pipes[0], 'Content-Length: ' . strlen($body) . "\r\n\r\n" . $body);
};
$ask = function (int $id, string $method, array $params) use ($pipes, $send): mixed {
    $send(['id' => $id, 'method' => $method, 'params' => $params]);
    while (true) {
        $length = 0;
        while (($line = fgets($pipes[1])) !== false && trim($line) !== '') {
            if (stripos($line, 'Content-Length:') === 0) {
                $length = (int) substr($line, 15);
            }
        }
        if ($length === 0) {
            throw new RuntimeException('Phpactor が終了しました: ' . file_get_contents(__DIR__ . '/stderr'));
        }
        $message = json_decode(stream_get_contents($pipes[1], $length), true);
        if (isset($message['method'], $message['id'])) {
            $send(['id' => $message['id'], 'result' => null]);
        } elseif (($message['id'] ?? null) === $id) {
            return $message['result'] ?? null;
        }
    }
};
$definition = fn (int $id, int $line, int $character): mixed => $ask($id, 'textDocument/definition', [
    'textDocument' => ['uri' => $uri],
    'position' => ['line' => $line, 'character' => $character],
]);

try {
    $ask(1, 'initialize', ['processId' => getmypid(), 'rootUri' => 'file://' . $root, 'capabilities' => new stdClass()]);
    $send(['method' => 'initialized', 'params' => new stdClass()]);
    $send(['method' => 'textDocument/didOpen', 'params' => ['textDocument' => [
        'uri' => $uri, 'languageId' => 'php', 'version' => 1, 'text' => $source,
    ]]]);
    $inner = $definition(2, 7, 21);
    // `$outer->target()` の `target`。`$outer` の型が分からないと答えられない。
    $outer = $definition(3, 5, 18);
} finally {
    proc_terminate($server, 9);
}
echo json_encode(['inner' => $inner, 'outer' => $outer]), "\n";
exit($inner !== null && $outer !== null ? 0 : 1);
