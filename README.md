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
| `memm n [name] [prompt]` / `memm new [name] [prompt]` | 新規作成。省略した name と prompt はその場で聞く |
| `memm :<action>` | action を実行(例: `memm :review`) |
| `memm :` | action の一覧 |
| `memm action add <name>` | action を追加。`$EDITOR` で書く |
| `memm action edit <name>` | action を編集 |
| `memm action ls` | action の一覧 |
| `memm action rm <name>` | action を削除 |
| `memm model pull` | 音声認識のモデル(large-v3-turbo、約1.6GB)を取得する |
| `memm model rm` | モデルを削除する |
| `memm config ls` | 設定の一覧(既定値との区別も表示) |
| `memm config get <key>` | 設定の値を表示 |
| `memm config set <key> <value>` | 設定を変更 |
| `memm config unset <key>` | 設定を既定値に戻す |
| `memm doc` | frontmatter のスキーマを表示(優先度低) |
| `memm check` | frontmatter を検証(優先度低) |

一覧の1行は「名前 / 最終利用時刻 / 本文」。本文は README の本文のうち、見出しを除いた最初の空でない行(`memm new` の最初の指示が入る場所)。端末の幅に収め、あふれたら `…` で省略する。

## 起動の流れ

1. プロジェクトを選ぶ、または作る。
2. `code .` で VS Code を開く。
3. 同じターミナルでエージェントを起動する。

エージェントなどの設定は DB(`memm.db`)に保存し、`memm config` で変更する。設定ファイルは持たない。
新規と再開で起動コマンドを分ける。

```
memm config set agent kiro
memm config set agents.kiro.new "kiro-cli chat --trust-all-tools"
memm config unset agents.kiro.new      # 既定値に戻す
```

| キー | 既定値 | 内容 |
|---|---|---|
| `editor` | `code` | プロジェクトを開くエディタ |
| `agent` | `claude` | 使うエージェントの名前 |
| `agents.<name>.new` | 下の表 | 新規起動のコマンド |
| `agents.<name>.resume` | 下の表 | 再開起動のコマンド |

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

- `memm new`: 最初の指示(`prompt`)を受け取り、README の本文(見出しの下)に書く。`new` で起動し、初期プロンプトは「README.md を読んで従って」に最初の指示を続けたもの。指示は空でもよく、空なら本文には何も足さない。
- `memm resume`: 起動前に README の frontmatter の `files` と `forAgents` を、`memm` が持つ最新の内容で上書きする。それ以外のキー(`lookupDirs` など)、本文、コメントには触れない。内容が変わらないときは書き込まない。そのあと `resume` で起動する。会話はプロジェクトのディレクトリ単位で分かれるので、`memm` 側でセッションを探す必要はない。過去の会話がなければ `new` にフォールバックする。
- エージェントは常にプロジェクトのルート(`~/.memm/<name>`)で起動する。

再開時は、登録済みの `lookupDirs` を表示し、`+ add dir...` で追加できるダイアログを出す。
`lookupDirs` は絞り込まない。書かれているものはすべて見に行く対象。

## 音声入力

`memm new` の最初の指示を、音声で入力できる。音声認識は whisper.cpp を `memm` に埋め込んで使う(`whisper-rs`)。録音は `cpal`。外部のコマンドや、ネットワークへの音声の送信はない。

```
First instruction
> 音声で入力
  キーボードで入力
  指示なし
🎙  録音中... 話し終わったら Enter
文字起こし中...
First instruction (empty to skip): 認証基盤の移行を設計してください。   ← 直せる
```

- モデルは1つだけ(`ggml-large-v3-turbo.bin`、言語は日本語)。`memm model pull` で取得する。モデルがなければ、音声の選択肢は出ず、キーボードの入力だけになる。
- 録音は 16kHz モノラルに変換して渡す。録音を始めると同時に、裏でモデルを読み込む(話している間に読み込みが終わる)。
- 無音、または短すぎる録音は、幻覚を避けるために文字起こしせず、キーボード入力に戻す。
- 文字起こしの結果は、そのまま確定せず、入力欄に入れて直せるようにする。
- 初回はマイクの許可を、使っているターミナルアプリに求められる。
- モデルの置き場は `~/.config/memm/models/`(仮置き)。
- ビルドには cmake と Xcode CLT が要る。macOS は Metal を使う。
- 話しながら文字が出るリアルタイム認識は、今はやらない。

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
- Web エディタ(VS Code に任せる)
- `memm add-dir`(直接編集とダイアログで足りるため。必要になったら追加)
- action の再開モード、`-p` による1回きり実行(必要になったら追加)
