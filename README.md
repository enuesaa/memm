# memm

Claude Code / Codex / kiro-cli など、コーディングエージェントを使うときのローカル用ツール。
リポジトリ横断の作業や設計など、特定のリポジトリに紐づかない成果物の置き場を `~/.memm/<name>` に作る(Home Repo パターン)。
各リポジトリにファイルが散らばるのを防ぐ。

## 構成

```
~/.memm/<name>/            # プロジェクトだけ。実ファイルのみ置く
├── README.md              # 人間が書く。frontmatter に見に行くべきディレクトリ
├── RESULTS.md             # エージェントが書く。結論と成果物(決定事項を含む)
└── NOTES.md               # エージェントが書く。経緯、調査、メモ

~/.config/memm/            # メタ情報
└── memm.db                # sqlite。設定、action、利用履歴など
```

- プロジェクト名はディレクトリ名。小文字英数とハイフン。
- エージェントへの指示は README の frontmatter の `forAgents` に1行の文章で書く(`memm new` が雛形を生成する)。本文は人間のための欄で、目障りにならない。`AGENTS.md` や `CLAUDE.md` は使わない。
- `~/.memm/` 直下にはプロジェクトのディレクトリ以外を置かない。

## コマンド

| コマンド | 動作 |
|---|---|
| `memm` | 一覧を表示。上が履歴、一番下に create new |
| `memm r` / `memm resume` | 再開用の一覧(create new なし) |
| `memm r <name>` / `memm resume <name>` | 名前を指定して直接再開 |
| `memm n` / `memm new` | 新規作成。名前、lookupDirs の選択、聞き取り、本番の起動の順に進む(引数は取らない) |
| `memm prune` | 一覧から複数選んで、プロジェクトを削除する。Space で選択、Enter で確定(何も選ばなければカーソルの1つ)。削除の前に確認する |
| `memm :<action>` | action を実行(例: `memm :review`) |
| `memm :` | action の一覧 |
| `memm action add <name>` | action を追加。`$EDITOR` で書く |
| `memm action edit <name>` | action を編集 |
| `memm action ls` | action の一覧 |
| `memm action rm <name>` | action を削除 |
| `memm config ls` | 設定の一覧(既定値との区別も表示) |
| `memm config get <key>` | 設定の値を表示 |
| `memm config set <key> <value>` | 設定を変更 |
| `memm config unset <key>` | 設定を既定値に戻す |
| `memm doc` | frontmatter のスキーマを表示(優先度低) |
| `memm check` | frontmatter を検証(優先度低) |

一覧の1行は「名前 / 最終利用時刻 / 本文」。本文は README の本文のうち、見出しを除いた最初の空でない行(`memm new` の聞き取りで書かれる指示が入る場所)。端末の幅に収め、あふれたら `…` で省略する。

## 起動の流れ

1. プロジェクトを選ぶ、または作る。
2. プロジェクトを開く。既定は内蔵のビューアー(下記)。`memm config set editor code` で VS Code にもできる。
3. 同じターミナルでエージェントを起動する。

### ビューアー

プロジェクトの Markdown を読むためのもの。読み取り専用で、編集はしない。

- エージェントが動いている間だけ、`memm` のプロセスの中で動く。エージェントを終了すると止まる。
- ブラウザで `http://localhost:3000/` を開く。ポートが使用中なら次の空きを使う。
- 表示するのは、プロジェクト直下の `.md` だけ(README、RESULTS、NOTES を先に)。frontmatter は小さく表示する。
- ファイルが変わると、2秒以内に画面が更新される。
- 安全面: `127.0.0.1` だけで待ち受ける。`Host` ヘッダーを確かめる(DNS リバインディング対策)。返すのは一覧にある `.md` だけで、`..` やシンボリックリンクで外に出られない。Markdown の中の生の HTML は文字として表示し、CSP でスクリプトと外部の読み込みを止める。

エージェントなどの設定は DB(`memm.db`)に保存し、`memm config` で変更する。設定ファイルは持たない。
新規と再開で起動コマンドを分ける。

```
memm config set agent kiro
memm config set agents.kiro.new "kiro-cli chat --trust-all-tools"
memm config unset agents.kiro.new      # 既定値に戻す
```

| キー | 既定値 | 内容 |
|---|---|---|
| `editor` | `web` | プロジェクトを開くもの。`web` は内蔵のビューアー。それ以外はそのコマンドで開く(例: `code`) |
| `agent` | `claude` | 使うエージェントの名前 |
| `agents.<name>.new` | 下の表 | 新規起動のコマンド |
| `agents.<name>.resume` | 下の表 | 再開起動のコマンド |
| `lookup.roots` | (空) | lookupDirs の候補を探すディレクトリ。カンマ区切りで複数指定できる。例: `~/repos` |
| `web.port` | `3000` | ビューアーのポート。使用中なら次の空きを使う(20個まで) |

組み込みのエージェント(`agents.<name>` を設定していなければ、これを使う):

| 名前 | new | resume |
|---|---|---|
| `claude` | `claude` | `claude -c`(カレントディレクトリの最新の会話を再開) |
| `kiro` | `kiro-cli chat` | `kiro-cli chat --resume` |
| `codex` | `codex` | `codex resume --last` |

- DB に値があればそれを使い、なければ組み込みの既定値を使う。`memm config unset` で DB の値を消すと既定値に戻る。
- 新しい名前のエージェントも、`agents.<name>.new` と `agents.<name>.resume` を `set` すれば追加できる。
- 存在しないキーの `set` は、キーの一覧を示してエラーにする。
- DB なので手では編集できない。確認は `memm config ls` で行う。
- 起動するときは、使う方のコマンドだけを要求する。`new` だけを設定したエージェントでも、`memm new` は動く。`memm resume` は `resume` が未設定ならエラーにする。
- 以前の `~/.config/memm/config.toml` は読まない。ファイルが残っていると、使われない旨の警告を出す。

- `memm new`: 次の順で進む。
  1. 名前を聞く。使えない文字や、すでにある名前は、入力の時点で弾く。
  2. lookupDirs を複数選択する。候補は、設定 `lookup.roots` の各ディレクトリの直下(隠しディレクトリを除く)。未設定なら選択は出さず、空で作る。
  3. プロジェクトを作り、選んだディレクトリを frontmatter の `lookupDirs` に書く。エディタを開く。
  4. 聞き取り用のエージェントを、新規セッションで起動する。聞き取り用は、話した内容(音声入力など)を README の本文に書き取るだけで、解釈、提案、調査はしない。誤認識や意味の通らない箇所だけを聞き返す。プロンプトは `memm` に組み込み。音声入力そのものはエージェント側の機能を使い、`memm` は扱わない。
  5. 聞き取り用が終了したら、README の本文に指示があるかを確かめる。なければ、キーボードで入力させる。それでも空なら、本番は起動しない。
  6. 本番のエージェントを、新規セッションで起動する(`claude -c` は使わない)。初期プロンプトは「README.md を読んで従って」。
  
  聞き取り用と本番は、同じエージェント(`agent` の設定)を使う。
- `memm resume`: 聞き取りはしない。起動前に README の frontmatter の `files` と `forAgents` を、`memm` が持つ最新の内容で上書きする。それ以外のキー(`lookupDirs` など)、本文、コメントには触れない。内容が変わらないときは書き込まない。そのあと `resume` で起動する。会話はプロジェクトのディレクトリ単位で分かれるので、`memm` 側でセッションを探す必要はない。過去の会話がなければ `new` にフォールバックする。
- エージェントは常にプロジェクトのルート(`~/.memm/<name>`)で起動する。

再開時は、登録済みの `lookupDirs` を表示し、`+ add dir...` で追加できるダイアログを出す。
`lookupDirs` は絞り込まない。書かれているものはすべて見に行く対象。

## action

名前を付けたプロンプトを `memm :<名前>` で呼び出す。エージェントを問わず同じ名前で使える。
定義は `~/.config/memm/memm.db` の `actions(name, description, prompt)` に保存する。名前に `:` は含めない。

```
$ memm :review
```

- 実行場所: `~/.memm/<name>/` 配下(サブディレクトリを含む)で打つと、そのプロジェクトで実行する。それ以外では、プロジェクトの一覧から選ぶ。リポジトリの中で打っても、その場のコードは対象にしない。
- 起動: 常に新規セッション、常に対話。出力を見て追加で指示できる。
- プロンプト: 「README.md を読んで従って」の後に action の内容を続ける。`forAgents` の指示により、`lookupDirs` のディレクトリも見に行き、結果は `RESULTS.md` に書く。

## README の frontmatter

見に行くべきディレクトリを書く。許可や制限ではなく案内。

```yaml
---
lookupDirs:                        # 任意。見に行くべきディレクトリ
  - path: ~/repos/memm        # 必須。~ から始める
    note: CLI 本体                 # 任意
files:                             # 任意。各ファイルが誰のためのものか
  README.md: 人間用
  RESULTS.md: agent用。結論と成果物
  NOTES.md: agent用。経緯と調査
forAgents: lookupDirs を見に行く。   # 任意。エージェントへの指示を1行の文章で
---
```

- `files` と `forAgents` は `memm` が管理する。`memm resume` のたびに上書きされるので、手で書き換えても戻る。
- `name` は持たない。ディレクトリ名が正。
- 未知のキーは警告して無視する。`lookupDirs` の path が存在しない場合も警告にとどめる。
- エージェントと人間のどちらも frontmatter を直接編集してよい。
- 書式は `memm doc` で確認でき、`memm check` で検証できる(優先度低)。それまでは、README の雛形に書式を直接書く。

## 見送った案

- `.memm` ファイルを置いて作業中のリポジトリから `~/.memm/<name>` へ sync する案
- Web エディタ(編集はしない。読み取り専用のビューアーだけにした)
- `memm add-dir`(直接編集とダイアログで足りるため。必要になったら追加)
- action の再開モード、`-p` による1回きり実行(必要になったら追加)
