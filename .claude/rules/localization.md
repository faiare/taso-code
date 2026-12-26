---
paths:
  - "src/**"
---

# 画面の文の言語

- 画面・通知・メニュー・読み上げに出す文は、使う場所に `tr!("日本語", "English", "한국어")` と書く。値を差し込むなら `tr_format!`（差し込めるのは変数の名前だけなので、先に `let` に置く）。訳し忘れは `localization` のテストが見つける。
  - 訳さないもの: 標準エラーへの記録（`eprintln!`）、`git` やシェルに渡す文字、ログや出力の読み取りに使う文字、テスト。
  - 文を「を」「の」などの切れ端でつなぐと、ほかの言語で語順が合わない。1 つの文は 1 つの `tr_format!` にする。英語の単数と複数は `localization::plural`。
- 文は、描くたびに作る。`const` や、ビューの持つ値に入れると、言語を切り替えても変わらない（`const` は関数にする）。入力欄の薄い文は、欄が覚えるので `localization::set_placeholder` で付ける。出した後の知らせや、動いた結果の文はそのままでよい。
- 文を ID・比較・保存する値に使わない。言語で変わる。
- 言葉をそろえる（日・英・韓）: プロジェクト project 프로젝트／実行の構成 run configuration 실행 구성／言語サーバー language server 언어 서버／索引 index 색인／制限モード restricted mode 제한 모드／信頼 trust 신뢰／整形 reformat 서식 지정／使用箇所 usages 사용 위치／問題 problems 문제／差分 diff 차이／ステージ stage 스테이지／コミット commit 커밋／ブランチ branch 브랜치／プル pull 풀／プッシュ push 푸시／ゴミ箱 Trash 휴지통／操作 action 작업／キー shortcut 단축키／ファイルの種類 file type 파일 유형／ディレクトリ directory 디렉터리／クローン clone 복제／名前の変更 rename 이름 바꾸기／マージ merge 병합／リセット reset 재설정／既定に戻す Reset to default 기본값으로 재설정／やめる・キャンセル Cancel 취소。英語は文頭だけ大文字（sentence case）、韓国語の文は「-습니다」体。「できません」は、英語では Couldn't …・can't …（cannot と書かない）。引用符は、日本語 「」、英語 “ ”、韓国語 ‘ ’、英語のアポストロフィは '。
