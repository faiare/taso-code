<?php

// 隣の phpactor.phar を、不具合を直して動かす。Taso Code が書いたもの。
//
// Phpactor は `$argv[0]` で子プロセス（診断など）を起動するので、そこでもこのファイルが使われる。

(static function (): void {
    // phar の中のファイルの 1 か所を書き換えて、先に定義する（phar の中の同じクラスは読まれない）。
    $patch = static function (string $file, string $pattern, string $replacement, string $what): void {
        $source = @file_get_contents('phar://' . __DIR__ . '/phpactor.phar/lib/WorseReflection/Core/' . $file);
        $patched = preg_replace($pattern, $replacement, (string) $source, -1, $count);
        if ($count !== 1) {
            fwrite(STDERR, "Taso Code: Phpactor の{$what}\n");
            return;
        }
        eval('?>' . $patched);
    };

    // 追加スタブ用の Reflector にキャッシュを足す。ないと、スタブの `@mixin` が指すクラスを、
    // メンバー 1 つごとに解析し直す。上流では https://github.com/phpactor/phpactor/pull/3091 で
    // 直っている。
    $patch(
        'ServiceLocator.php',
        '/(->addMemberProvider\(new DocblockMemberProvider\(\)\))(\s*->build\(\);)/',
        '$1->enableCache()$2',
        'スタブのキャッシュを有効にできません'
    );

    // 変数の型などの解析結果（Frame）を、尋ねた位置を囲む最も内側の関数ごとに覚えさせる。
    // もとはメソッドごとなので、クロージャの中を尋ねると、その中の変数だけの結果をメソッド全体の
    // ものとして使い回し、ファイルが変わるまで、ほかの場所の定義やホバーに答えなくなる。
    $patch(
        'Inference/FrameResolver.php',
        '/(\$scopeKey = sprintf\(\'scope:%s)(\', spl_object_id\(\$scopedNode\))\);'
            . '(\s*\$scopeExtentKey = sprintf\(\'scopex:%s)(\', spl_object_id\(\$scopedNode\))\);/',
        '$function = spl_object_id($node->getFirstAncestor(FunctionLike::class) ?? $scopedNode);'
            . ' $1:%s$2, $function);$3:%s$4, $function);',
        'クロージャの解析結果の取り違えを直せません'
    );
})();

require __DIR__ . '/phpactor.phar';
