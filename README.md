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
~/.memm/<name>/            # プロジェクトだけ。実ファイルのみ置く
├── README.md              # 人間用。frontmatter でエージェントに見に行く先を案内する
├── RESULTS.md             # エージェント用。結論と成果物(決定事項を含む)
└── NOTES.md               # エージェント用。経緯、調査、メモ

~/.config/memm/            # メタ情報
└── memm.db                # sqlite。設定と action
```

- プロジェクト名はディレクトリ名。小文字英数とハイフン。
- `~/.memm/` 直下にはプロジェクトのディレクトリ以外を置かない。
- エージェントへの指示は README の frontmatter(`forAgents`、`files`)に書く。本文は人間のための欄。`AGENTS.md` や `CLAUDE.md` は使わない。
- エージェントは常にプロジェクトのルート(`~/.memm/<name>`)で起動する。子プロセスには環境変数 `MEMM_PROJECT=<name>` を渡す。

## コマンド

| コマンド | 動作 |
|---|---|
| `memm` | プロジェクトの一覧(最近使った順)。一番下に `+ create new` |
| `memm r` / `memm resume` | 再開用の一覧(create new なし) |
| `memm r <name>` / `memm resume <name>` | 名前を指定して直接再開 |
| `memm n` / `memm new` | 新規作成。名前 → lookupDirs → 聞き取り → 本番の起動、の順に進む。引数は取らない |
| `memm prune` | 一覧から複数選んで、プロジェクトを削除する。削除の前に確認する |
| `memm :<action>` | action を実行(例: `memm :review`) |
| `memm :` | action の一覧 |
| `memm action add <name> [-d <説明>]` | action を追加。プロンプトは `$EDITOR` で書く |
| `memm action edit <name>` | action を編集 |
| `memm action ls` | action の一覧 |
| `memm action rm <name>` | action を削除 |
| `memm config ls` | 設定の一覧(既定値には `(default)` が付く) |
| `memm config get <key>` | 設定の値を表示 |
| `memm config set <key> <value>` | 設定を変更 |
| `memm config unset <key>` | 設定を既定値に戻す |
| `memm -h` / `memm --help` | ヘルプ(`help` サブコマンドはない) |

## 流れ

### `memm new`

1. **name**: 使えない文字や、すでにある名前は、入力の時点で弾く。
2. **lookupDirs**: 複数選択する。候補は、設定 `lookup.roots` の各ディレクトリの直下(隠しディレクトリを除く)。何も選ばずに Enter で、lookupDirs なしで確定する。`lookup.roots` が未設定なら、ヒントを出してこの手順を飛ばす。
3. プロジェクトを作り、選んだディレクトリを `lookupDirs` に書く。ビューアー(またはエディタ)を開く。
4. **聞き取り**: 聞き取り用のエージェントを新規セッションで起動する。話した内容を README の本文に書き取るだけで、解釈、提案、調査はしない。誤認識や意味の通らない箇所だけを聞き返す。
5. 聞き取り用が終了したら、README の本文に指示があるかを確かめる。なければキーボードで入力させる。それでも空なら、本番は起動しない。
6. 本番のエージェントを新規セッションで起動する。初期プロンプトは「README.md を読んで従ってください。」。

聞き取り用と本番は、同じエージェント(`agent` の設定)を使う。

### `memm resume`

1. README の frontmatter の `files` と `forAgents` を、`memm` が持つ最新の内容で上書きする。それ以外(`lookupDirs`、本文、コメント)には触れない。内容が変わらないときは書き込まない。
2. `lookupDirs` を表示し、ビューアー(またはエディタ)を開く。
3. `resume` のコマンドでエージェントを起動する。会話はディレクトリ単位で分かれるので、`memm` はセッションを管理しない。再開のコマンドが3秒以内に失敗したら(再開できる会話がない)、`new` のコマンドで起動し直す。

### 一覧

```

❯ aaaa   52m ago      これ、どのぐらい古いと思う？…
  aaa    55m ago      Go言語でバックエンドアプリを…

  + create new
```

- 列は「名前 / 最終利用 / 本文」。最終利用は、プロジェクト直下のファイルの最新の更新時刻。本文は、README の本文のうち見出しを除いた最初の空でない行(聞き取りで指示が書かれる場所)。行は端末の幅に収める(折り返さない)。
- ↑↓(または Ctrl-P / Ctrl-N)で移動、Enter で決定。文字を打つと、名前と本文で絞り込む。Esc は絞り込みを消す(空ならキャンセル)。Ctrl-C でキャンセル。
- `+ create new` の上の空行は選べない。10件を超えると、そこに `↓ N more` と出る。
- 複数選択(`memm prune`、lookupDirs): Space で選択を切り替える。← → は使わない。`memm prune` では、何も選ばずに Enter でカーソルの1つを選ぶ。
- 一覧の前の空行は、`memm` だけ。サブコマンドでは入れない。

### action

名前を付けたプロンプトを `memm :<名前>` で呼び出す。エージェントを問わず同じ名前で使える。`memm.db` の `actions(name, description, prompt)` に保存する。名前に `:` は含めない。

- 実行場所: `~/.memm/<name>/` 配下(サブディレクトリを含む)で打つと、そのプロジェクトで実行する。それ以外では、プロジェクトの一覧から選ぶ。リポジトリの中で打っても、その場のコードは対象にしない。
- 常に新規セッション、常に対話。
- プロンプト: 「README.md を読んで従ってください。」の後に action の内容を続ける。`forAgents` の指示により、`lookupDirs` も見に行き、結果は `RESULTS.md` に書く。
- action ではビューアーを開かない。

## ビューアー

プロジェクトの Markdown を読むためのもの。読み取り専用。既定で `code .` の代わりに開く。

- エージェントが動いている間だけ、`memm` のプロセスの中で動く(`memm new` では、聞き取りから本番まで同じ画面を使う)。エージェントを終了すると止まる。
- ブラウザで `http://localhost:3000/` を開く。ポートが使用中なら次の空きを使う(20個まで)。
- 表示するのは、プロジェクト直下の `.md` だけ(README、RESULTS、NOTES を先に)。frontmatter は上に小さく表示する。ダークテーマのみ。
- ファイルが変わると、2秒以内に画面が更新される。
- 安全面: `127.0.0.1` だけで待ち受ける。`Host` ヘッダーを確かめる(DNS リバインディング対策)。返すのは一覧にある `.md` だけで、`..` やシンボリックリンクで外に出られない。Markdown の中の生の HTML は文字として表示し、CSP でスクリプトと外部の読み込みを止める。
- `memm config set editor code` で VS Code にもできる。

## 設定

設定は `memm.db` に保存し、`memm config` で変更する。設定ファイルは持たない。

```
memm config set agent kiro
memm config set agents.kiro.new "kiro-cli chat --trust-all-tools"
memm config unset agents.kiro.new      # 既定値に戻す
```

| キー | 既定値 | 内容 |
|---|---|---|
| `agent` | `claude` | 使うエージェントの名前 |
| `agents.<name>.new` | 下の表 | 新規起動のコマンド |
| `agents.<name>.resume` | 下の表 | 再開起動のコマンド |
| `editor` | `web` | プロジェクトを開くもの。`web` は内蔵のビューアー。それ以外は `<editor> .` で開く |
| `lookup.roots` | (空) | lookupDirs の候補を探すディレクトリ。カンマ区切りで複数指定できる |
| `web.port` | `3000` | ビューアーのポート(1〜65535) |

組み込みのエージェント:

| 名前 | new | resume |
|---|---|---|
| `claude` | `claude` | `claude -c` |
| `kiro` | `kiro-cli chat` | `kiro-cli chat --resume` |
| `codex` | `codex` | `codex resume --last` |

- DB に値があればそれを使い、なければ組み込みの既定値を使う。
- 新しいエージェントは、`agents.<name>.new` と `agents.<name>.resume` を `set` すれば追加できる。起動のときは使う方だけを要求する(`new` だけでも `memm new` は動く)。
- 存在しないキーの `set` は、キーの一覧を示してエラーにする。
- コマンドは空白で区切り、シェルを通さずに実行する。プロンプトは最後の引数として渡す。
- 以前の `~/.config/memm/config.toml` は読まない。残っていると警告を出す。

## README の frontmatter

エージェントに見に行く先を案内する。許可や制限ではない。

```yaml
---
lookupDirs:                        # 見に行くべきディレクトリ
  - path: "~/repos/memm"           # 必須。~ から始める
    note: CLI 本体                 # 任意
files:                             # memm が管理する
  README.md: 人間用
  RESULTS.md: agent用。結論と成果物
  NOTES.md: agent用。経緯と調査
forAgents: lookupDirs を見に行く。   # memm が管理する
---

# <name>

(聞き取りで書かれた指示)
```

- `files` と `forAgents` は `memm` が管理する。`memm resume` のたびに上書きされるので、手で書き換えても戻る。
- `name` は持たない。ディレクトリ名が正。
- `lookupDirs` と本文は、人間もエージェントも直接編集してよい。

## UI

- プロジェクトの一覧と複数選択は `ratatui`(全画面ではなく、その場の数行に描くインライン表示。`src/picker.rs`)。文字の入力と確認は `inquire`。
- 色は 24bit で指定する(端末の「灰色」は白に近く描かれることがあるため)。選択中と入力した値は琥珀色 `#E5C07B`、選んでいない項目は `#D7DAE0`、本文は `#ABB2BF`、ラベルや補足は `#7F848E`。
- CLI の表示は英語。エージェントに渡すプロンプトと README の雛形は日本語。
- `memm` の終了時は必ずカーソルを表示に戻す(エージェントが隠したまま終わることがあるため)。エージェントの実行中の Ctrl-C で `memm` は終了しない(止めるかはエージェントが決める)。

## 開発

```bash
cargo test
cargo install --path . --force
```

CI(`.github/workflows/ci.yml`)は push のたびに `cargo build` を実行する。

## 未実装

- 再開時の `+ add dir...`(ダイアログで lookupDirs を足す)。今は frontmatter を直接編集する。
- `memm doc`(frontmatter のスキーマを表示)と `memm check`(検証。壊れた YAML、`path` の欠け、存在しないディレクトリ、未知のキー)。今は未知のキーを黙って無視し、壊れた frontmatter は一覧で警告を出すだけ。
- 利用履歴の DB 記録。最終利用はファイルの更新時刻から求めている。
- lookupDirs の `note` の表示。

## 既知の問題

- `memm new` を聞き取りの途中で止める(Ctrl-C など)と、プロジェクトのディレクトリが残る。そのあと `memm resume` すると、`claude -c` で聞き取りのセッションが再開される。
- 聞き取り用が役割どおりに振る舞うかは、エージェント次第。書き取り以外をし始めたら `HEARING_PROMPT` を調整する。
- 古い版で作ったプロジェクトには、frontmatter に `dirs:` や `summary:` が残っていることがある。`memm` はもう読まないので、`dirs` は手で `lookupDirs` に直す。
- `cargo test` は OS の一時ディレクトリに、一時的なディレクトリを作って消す。

## 見送った案

- 作業中のリポジトリに `.memm` ファイルを置いて、`~/.memm/<name>` へ sync する案。
- Web エディタ。ビューアーは、あえて読み取り専用にした。
- `memm add-dir`。直接編集で足りる。
- `memm ls` と `memm rm`(一覧と `memm prune` に置き換えた)。
- action の再開モードと、`-p` による1回きりの実行。
