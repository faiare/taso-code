<?php

// 隣の phpactor.phar を、追加スタブ用の Reflector にキャッシュを足して動かす。Taso Code が書いたもの。
//
// キャッシュがないと、スタブの `@mixin` が指すクラスを、メンバー 1 つごとに解析し直す。
// 上流では https://github.com/phpactor/phpactor/pull/3091 で直っている。
//
// Phpactor は `$argv[0]` で子プロセス（診断など）を起動するので、そこでもこのファイルが使われる。

(static function (): void {
    $source = @file_get_contents('phar://' . __DIR__ . '/phpactor.phar/lib/WorseReflection/Core/ServiceLocator.php');
    $patched = preg_replace(
        '/(->addMemberProvider\(new DocblockMemberProvider\(\)\))(\s*->build\(\);)/',
        '$1->enableCache()$2',
        (string) $source,
        -1,
        $count
    );
    if ($count !== 1) {
        fwrite(STDERR, "Taso Code: Phpactor のスタブのキャッシュを有効にできません\n");
        return;
    }
    // 先に定義しておくと、phar の中の同じクラスは読まれない。
    eval('?>' . $patched);
})();

require __DIR__ . '/phpactor.phar';
