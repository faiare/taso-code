#!/bin/sh
# 配布するアプリを作り、GitHub のリリースの下書きに上げる。
#
#   TASO_TEAM_ID=<Team ID> ./macos/release.sh build   署名・公証した zip を target/dist に作る
#   TASO_TEAM_ID=<Team ID> ./macos/release.sh draft   作った zip を下書きに上げる（公開はしない）
#
# 先に、Developer ID Application の証明書をキーチェーンに入れ、公証の認証情報を登録しておく:
#   xcrun notarytool store-credentials taso-code --apple-id <Apple Account> --team-id <Team ID>
# 登録した名前が違うときは、TASO_NOTARY_PROFILE で渡す。
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"

fail() {
    printf 'release: %s\n' "$1" >&2
    exit 1
}

name="Taso Code"
identifier="app.taso-code"
profile=${TASO_NOTARY_PROFILE:-taso-code}
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
app="target/release/$name.app"
dist="target/dist"
archive="Taso-Code-$version-aarch64.zip"
notes="macos/release-notes/$version.md"

# 会社など、ほかのチームの証明書で署名しないよう、チームは必ず明示させる。
team=${TASO_TEAM_ID-}
[ -n "$team" ] || fail "TASO_TEAM_ID に、署名するチームの ID を渡してください"
case "$team" in
    *[!A-Z0-9]*) fail "TASO_TEAM_ID が正しくありません: $team" ;;
esac

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
trap 'exit 1' HUP INT TERM

require_clean_tree() {
    [ -z "$(git status --porcelain)" ] || fail "コミットしていない変更があります"
}

# 決めたチームの Developer ID で署名した、このアプリであることを確かめる。
verify_signature() {
    codesign --verify --strict --verbose=2 \
        -R="identifier \"$identifier\" and anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = \"$team\"" \
        "$1" || fail "署名が、チーム $team の Developer ID のものではありません"
}

# 利用者のコンピューターと同じように、公証まで済んでいることを確かめる。
verify_notarized() {
    verify_signature "$1"
    xcrun stapler validate "$1"
    spctl --assess --type execute --verbose=2 "$1"
}

# 拡張属性を入れると、展開の仕方によって余分なファイルができ、署名が壊れる。
pack() {
    ditto -c -k --norsrc --noextattr --noqtn --noacl --keepParent "$app" "$1"
}

build() {
    require_clean_tree
    [ -f "$notes" ] || fail "$notes がありません"

    identity=$(security find-identity -v -p codesigning |
        awk -v suffix="($team)\"" '/"Developer ID Application: / && index($0, suffix) { print $2 }' |
        sort -u)
    case "$identity" in
        '') fail "チーム $team の Developer ID Application の証明書がありません" ;;
        *[!A-F0-9]*) fail "チーム $team の Developer ID Application の証明書が 2 つ以上あります" ;;
    esac
    # 認証情報の間違いは、時間のかかるビルドの前に見つける。
    xcrun notarytool history --keychain-profile "$profile" >/dev/null ||
        fail "公証の認証情報「${profile}」を使えません"

    TASO_SIGN_IDENTITY=$identity ./macos/bundle.sh
    [ "$(lipo -archs "$app/Contents/MacOS/taso-code")" = arm64 ] ||
        fail "arm64 のビルドではありません"
    verify_signature "$app"

    pack "$work/submit.zip"
    # 却下されても 0 で終わることがあるので、結果の中身で確かめる。
    xcrun notarytool submit "$work/submit.zip" --keychain-profile "$profile" \
        --wait --output-format json >"$work/result.json" || {
        cat "$work/result.json" >&2
        fail "公証に出せませんでした"
    }
    status=$(plutil -extract status raw -o - "$work/result.json")
    if [ "$status" != Accepted ]; then
        id=$(plutil -extract id raw -o - "$work/result.json")
        xcrun notarytool log "$id" --keychain-profile "$profile" >&2 || true
        fail "公証が通りませんでした（${status}）"
    fi
    xcrun stapler staple "$app"

    # 公証に出した zip には公証の結果が入っていないので、作り直す。
    rm -rf "$dist"
    mkdir -p "$dist"
    pack "$dist/$archive"
    mkdir "$work/unpacked"
    ditto -x -k "$dist/$archive" "$work/unpacked"
    verify_notarized "$work/unpacked/$name.app"
    (cd "$dist" && shasum -a 256 "$archive" >"$archive.sha256")

    require_clean_tree
    git rev-parse HEAD >"$dist/commit"
    echo "$dist/$archive"
}

draft() {
    require_clean_tree
    [ -f "$dist/$archive" ] && [ -f "$dist/commit" ] || fail "先に build を実行してください"
    commit=$(git rev-parse HEAD)
    [ "$(cat "$dist/commit")" = "$commit" ] ||
        fail "$archive は、いまのコミットから作ったものではありません"
    git fetch --quiet origin main
    git merge-base --is-ancestor "$commit" FETCH_HEAD ||
        fail "いまのコミットが、GitHub の main に入っていません"
    tags=$(git ls-remote --tags origin "refs/tags/v$version")
    [ -z "$tags" ] || fail "v$version は、もうあります"

    (cd "$dist" && shasum -a 256 -c "$archive.sha256")
    mkdir "$work/unpacked"
    ditto -x -k "$dist/$archive" "$work/unpacked"
    verify_notarized "$work/unpacked/$name.app"

    # タグは、下書きを公開したときに GitHub が付ける。
    gh release create "v$version" --draft --target "$commit" --title "$name $version" \
        --notes-file "$notes" "$dist/$archive" "$dist/$archive.sha256"
}

case "${1-}" in
    build) build ;;
    draft) draft ;;
    *) fail "使い方: TASO_TEAM_ID=<Team ID> $0 build|draft" ;;
esac
