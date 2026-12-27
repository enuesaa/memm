# memm

Claude Code / Codex / kiro-cli など、コーディングエージェントを使うときのローカル用ツール。
リポジトリ横断の作業や設計など、特定のリポジトリに紐づかない成果物の置き場を `~/.memm/<name>` に作る(Home Repo パターン)。各リポジトリにファイルが散らばるのを防ぐ。

```bash
cargo install --path .
memm config set lookup.roots "~/repos"   # lookupDirs の候補を探す場所
memm new
```

## 構成

```
~/.memm/<name>/            # プロジェクト
├── README.md              # 人間用。指示と、エージェントへの案内(frontmatter)
├── RESULTS.md             # エージェント用。結論と成果物(決定事項を含む)
└── NOTES.md               # エージェント用。経緯、調査、メモ

~/.config/memm/memm.db     # 設定と action(sqlite)
```

- プロジェクト名はディレクトリ名。小文字英数とハイフン。
- エージェントはプロジェクトのルートで起動する。環境変数 `MEMM_PROJECT=<name>` を渡す。
- `AGENTS.md` や `CLAUDE.md` は使わない。

## コマンド

| コマンド | 動作 |
|---|---|
| `memm` | プロジェクトの一覧(最近使った順)。一番下に `+ create new` |
| `memm new`(`n`) | 新規作成 |
| `memm resume [name]`(`r`) | 再開。名前を省くと一覧から選ぶ |
| `memm prune` | 一覧から複数選んで削除する |
| `memm :<action>` | action を実行。`memm :` で一覧 |
| `memm action add [name] [-d <説明>]` | action を追加。省いたものは順に聞く |
| `memm action edit [name]` | action を編集。名前を省くと一覧から選ぶ |
| `memm action rm <name>`、`ls` | action の削除、一覧 |
| `memm config ls` | 設定の一覧 |
| `memm config get / unset <key>`、`set <key> <value>` | 設定の表示、既定値に戻す、変更 |

### `memm new`

1. **name**: プロジェクト名。
2. **lookupDirs**: エージェントに見に行かせるディレクトリ。候補は `lookup.roots` の直下。選ばなくてもよい。
3. **聞き取り**: 聞き取り用のエージェントが、話した内容を README の本文に書き取る。解釈、提案、調査はしない。
4. 本番のエージェントを新規セッションで起動する。README に指示がなければ、その前にキーボードで入力させる。

### `memm resume`

frontmatter の `files` と `forAgents` を最新の内容に更新し、`resume` のコマンドで起動する。3秒以内に失敗したら、再開できる会話がないとみなして `new` のコマンドで起動し直す。

### 一覧の操作

- ↑↓ / Ctrl-P Ctrl-N で移動、Enter で決定、Esc / Ctrl-C でキャンセル。文字を打つと絞り込む(絞り込み中の Esc は、絞り込みを消す)。
- 複数選択では Space で切り替える。
- 最終利用は、プロジェクト直下のファイルの最新の更新時刻。

### action

プロジェクトは調査だけを行う。`lookupDirs` を変更させるときは、最初からある `memm :modify` を使う。調査の結論に沿って修正させる action で、`memm action edit modify` で内容を変えられ、`memm action rm modify` で元に戻る。

名前を付けたプロンプト。`~/.memm/<name>/` の配下で打つとそのプロジェクトで、それ以外では一覧から選んで実行する。常に新規セッションで、README を読ませた後に action の内容を続ける。

プロンプトは複数行で書ける。Enter で改行、Ctrl-S で保存、Esc でキャンセル(書きかけなら、もう一度押すと捨てる)。

## README の frontmatter

```yaml
---
lookupDirs:                        # 見に行くディレクトリ
  - path: "~/repos/memm"
    note: CLI 本体                 # 任意
files: ...                         # memm が管理する
forAgents: ...                     # memm が管理する
---
```

- エージェントへの案内であり、許可や制限ではない。エージェントの権限の設定(auto mode など)とは関係しない。
- `lookupDirs` と本文は、直接編集してよい。`files` と `forAgents` は `memm resume` のたびに上書きされる。

## 設定

| キー | 既定値 | 内容 |
|---|---|---|
| `agent` | `claude` | 使うエージェントの名前 |
| `agents.<name>.new` | 下の表 | 新規起動のコマンド |
| `agents.<name>.resume` | 下の表 | 再開起動のコマンド |
| `editor` | `web` | `web` は内蔵のビューアー。それ以外は `<editor> .` で開く(例: `code`) |
| `lookup.roots` | (空) | lookupDirs の候補を探すディレクトリ。カンマ区切りで複数指定できる |
| `web.port` | `28417` | ビューアーのポート。使用中なら次の空きを使う |

| エージェント | new | resume |
|---|---|---|
| `claude` | `claude` | `claude -c` |
| `kiro` | `kiro-cli chat` | `kiro-cli chat --resume` |
| `codex` | `codex` | `codex resume --last` |

- `agents.<name>.new` と `agents.<name>.resume` を `set` すれば、ほかのエージェントも使える。
- コマンドは空白で区切り、シェルを通さずに実行する。プロンプトは最後の引数として渡す。

## ビューアー

プロジェクト直下の `.md` をブラウザで読む。読み取り専用で、エージェントが動いている間だけ動く。ファイルが変わると自動で更新される。

- 変換は `pulldown-cmark`。見た目は `assets/` の自前の CSS で決める。バイナリに埋め込み、外部からは読み込まない。
- `127.0.0.1` だけで待ち受け、`Host` ヘッダーを確かめる。Markdown の中の生の HTML は文字として表示する。

## 開発

- 端末の表示は `ratatui` に揃える。色は `src/theme.rs` だけで決め、1つの色に1つの役割を持たせる。
- 一覧の前の空行は `memm` だけ。サブコマンドでは入れない。
- 他の人が書いたファイルは、ライセンスが許していてもリポジトリに置かない。ライブラリは Cargo の依存として使う。
- CI は `cargo fmt --check`、`cargo clippy`、`cargo test`。
- CLI の表示は英語。エージェントに渡すプロンプトと README の雛形は日本語。

## 未実装

- 再開時に lookupDirs を足すダイアログ。
- `memm doc`(frontmatter のスキーマを表示)と `memm check`(検証)。今は未知のキーを無視する。
- 利用履歴の DB 記録。
- lookupDirs の `note` の表示。

## 既知の問題

- `memm new` を聞き取りの途中で止めると、プロジェクトのディレクトリが残る。そのあと `memm resume` すると、聞き取りのセッションが再開される。
- 古い版のプロジェクトに残っている `dirs:` は読まない。手で `lookupDirs` に直す。

## 見送った案

- 作業中のリポジトリに `.memm` ファイルを置いて、`~/.memm/<name>` へ sync する案。
- Web エディタ。ビューアーは、あえて読み取り専用にした。
- action の再開モードと、`-p` による1回きりの実行。
