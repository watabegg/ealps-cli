# ealps-cli

信州大学 eALPS（Moodle）向けの非公式コマンドラインクライアント（`ealps`）です。

> [!WARNING]
> 各自のアカウントおよび大学・授業の規則の範囲内で使用してください。

## はじめに（AIから使う）

`ealps-cli` は信州大学 eALPS 向けの非公式ツールです。ローカル stdio MCP に対応した AI クライアントでの利用を前提としています（クラウドチャット単独では使えず、ローカルコマンド実行のみ可能な環境では CLI を使用します。Muse は実機未確認です）。

まずは次の依頼を AI にコピーして貼り付けてください。

> https://github.com/watabegg/ealps-cli と AGENTS.md を確認して、ローカル MCP（`ealps mcp serve`、既定サイト `2026/t`）を設定してください。そのうえで未提出課題を期限順に確認し、必要ならログイン画面を開いてください。

バイナリは[最新版の配布ページ](https://github.com/watabegg/ealps-cli/releases/latest)、設定のひな形は[設定例（mcp.example.json）](mcp.example.json)にあります。

課題の確認や小テスト状況の参照ができ、取得したデータは AI に渡ります（MCP から課題の提出や受験開始はできません）。ログインが必要なときは `ealps_login` がローカル画面（Linux では Zenity）を開くため、本人が ACSU ID・パスワード・WisePoint 画像パスワードの英字列を入力してください（チャットへの入力は禁止です）。画面が開かない場合は、端末で `ealps auth login --interactive` を実行します。設定ファイルの作成は不要で、セッションは 30 分間再利用され、`ealps auth logout` で削除できます。

## 対応範囲と動作要件

大学サイトでの動作確認は Linux で行っています。実行時に Python や Chrome は不要で、組み込みの QuickJS を使用して大学配信の認証用 JavaScript を実行します。

確認済みサイトは `2026/t`（`--site` オプションのデフォルト値）です。実機で確認できているのは認証、コース・活動・課題一覧の取得、提出結果の照合、資料のダウンロード、過去のクイズレビューの閲覧といった読み取り操作のみです。課題提出やクイズ操作などの書き込み操作は模擬フォームで一部を検証したのみで、クイズの開始は未検証です。特殊な試験条件や複合フォームには対応していません。

## ビルドとインストール

Linux でのビルドには以下が必要です。

- Rust（stable）
- C コンパイラ
- `pkg-config`
- OpenSSL 開発用ヘッダ

GitHub から直接インストールする場合

```bash
cargo install --locked --git https://github.com/watabegg/ealps-cli
```

クローンしたリポジトリからインストールする場合

```bash
cargo install --path . --locked
```

## 自動ログイン用の認証設定（任意）

既定の設定ファイルは `~/.config/ealps/env` です。`XDG_CONFIG_HOME` に絶対パスを指定している場合は `$XDG_CONFIG_HOME/ealps/env` を使います。設定ファイルのパーミッションは `600` にし、認証情報をリポジトリに含めないでください。

自動ログインを使う場合はリポジトリ直下で [env.example](env.example) をコピーし、コピー先に3つの認証項目を入力してください。既存の設定ファイルは上書きしません。

```bash
config_dir="${XDG_CONFIG_HOME:-$HOME/.config}/ealps"
mkdir -p "$config_dir"
(umask 077 && cp -n env.example "$config_dir/env")
```

設定ファイルの指定は `--env-file`、`EALPS_ENV_FILE`、既定のパスの順に優先します。明示したファイルを読めない場合はエラーで停止します。

```bash
# 今回だけ別の設定を使う
ealps --env-file "$HOME/.config/work/ealps" courses

# 以前の設定をこのシェルで引き続き使う
export EALPS_ENV_FILE="$HOME/.config/shinshu-portal-auth/env"
ealps courses
```

### セッションキャッシュ

認証情報は環境変数が設定ファイルより優先されます。`ACSU_LOGIN_MULTIFACTOR` には TOTP ではなく WisePoint の画像パスワードの英字列を指定します。

認証情報を設定した場合は、必要に応じて自動でログインします。対話ログインだけを使う場合は、セッションが切れたら本人が再度ログインしてください。ローカルで Moodle セッションを再利用する時間は最長 1800 秒です。保存先は Unix では本人だけがアクセスできる `XDG_RUNTIME_DIR` または `~/.cache/ealps`、Windows ではホーム配下の `AppData/Local/ealps` です。`--fresh` は CLI でキャッシュを無視して再認証するときに使います。

```bash
# 認証してキャッシュを更新
ealps auth login

# Moodle に通信せずローカルキャッシュの状態を確認
ealps auth status

# このアカウントのローカルキャッシュのみ削除
ealps auth logout
```

## 利用手順

通常の一覧や結果は JSON 形式で標準出力に返されます。

> [!NOTE]
> 以下のコマンド例に含まれる整数 ID（`12345` など）はすべて架空の例です。実行前に `ealps courses` や `ealps assignments` などで実際の ID を確認してください。

### コース・課題・資料の取得

```bash
# コース一覧を取得
ealps courses

# 指定コースの活動一覧を取得
ealps activities --course 12345

# 指定コースの課題一覧を取得（--unsubmitted で下書き・状態不明も含める）
ealps assignments --course 12345
ealps assignments --course 12345 --unsubmitted

# 資料や課題ファイルをダウンロード
ealps download 67891
ealps download 67892 --resource --out-dir ./downloads
```

### 課題の照合と提出

オンラインテキストは UTF-8 平文として扱い、比較時は空白を正規化して照合します。提出はファイルまたはオンラインテキストのどちらか一方のみを指定します。

```bash
# 提出状態の確認、またはローカルファイルとの照合
ealps verify 67890
ealps verify 67890 --file ./report.pdf
ealps verify 67890 --text-file ./answer.txt

# 新規課題を 1 件提出（--confirm 必須、ファイルまたはオンラインテキストのどちらか一方のみ）
ealps submit 67890 ./report.pdf --confirm
ealps submit 67890 --text-file ./answer.txt --confirm
```

### クイズの閲覧と解答

受験開始前に `quiz status` などで時間制限と受験回数を確認してください。`quiz start` を実行すると新しい受験 ID が返ります（完了済みのレビュー ID とは異なります）。`quiz save` は 1 ページ分を保存して次のページまたは概要へ進む操作であり、最終提出（`quiz finish`）とは別操作です。

```bash
# クイズ一覧・状態・過去のレビュー確認
ealps quiz list --course 12345
ealps quiz status 54321
ealps quiz review 54321 --attempt 111 --page 0

# クイズの開始・設問取得・保存・概要確認・最終提出
ealps quiz start 54321 --confirm
ealps quiz questions 54321 --attempt 222 --page 0
ealps quiz save 54321 --attempt 222 --page 0 --answers ./answers.json --confirm
ealps quiz summary 54321 --attempt 222
ealps quiz finish 54321 --attempt 222 --confirm
```

#### クイズの解答 JSON 例

ページ内の全項目のフィールド名と文字列値を指定します。単独のチェックボックスは真偽値（`true` / `false`）で指定してください。

```json
{
  "q111:1_answer": "0",
  "q111:2_answer": "記述式の解答例",
  "q111:3_choice0": true
}
```

## 提出の注意と終了コード

- 課題提出やクイズの更新・提出など、サーバー側の状態を変更する操作には `--confirm` が必須です。
- 提出の証跡は一時ディレクトリ内に保存されます。
- **提出に失敗した場合は、再試行する前に `verify` や `quiz status` などで現在の状態を確認してください。**

### 終了コード

- `0` は正常終了です。引数 `--file` / `--text-file` なしの `verify` による状態確認のみの場合は、結果の `ok` が `false` でも `0` を返します。
- `1` はエラー発生時です。標準エラー出力に `{"error": "..."}` の形式でエラーコードを出力します。
- `2` は引数が不正な場合（使い方を標準エラー出力に表示）、または処理自体は完了したものの結果 JSON の `ok` フィールドが `false` の場合（状態確認のみの `verify` を除く）です。
