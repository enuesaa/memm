# memm

Claude Code / Codex / kiro-cli など、コーディングエージェントを使うときのローカル用ツール。
リポジトリ横断の作業や設計など、特定のリポジトリに紐づかない成果物の置き場を `~/.memm/<name>` に作る(Home Repo パターン)。各リポジトリにファイルが散らばるのを防ぐ。

```bash
cargo install --path .
memm config set lookup.roots "~/repos"   # lookup の候補を探す場所
memm new
```

## 構成

```
~/.memm/
├── memm.db                # 設定、action、続きから話す会話の番号(sqlite)
└── <name>/                # プロジェクト
    ├── README.md          # 人間用。指示と、エージェントへの案内(frontmatter)
    ├── NOTE.md            # agent用。メモ。まだ形になっていないもの(後回しにしたこと、途中の考えなど)
    ├── ARTIFACT.md        # agent用。成果物(調査、設計、計画、作業のチェックリストなど)
    └── TIMELINE.md        # agent用。これまでの簡潔な履歴
```

- プロジェクト名はディレクトリ名。小文字英数とハイフン。
- エージェントはプロジェクトのルートで起動する。環境変数 `MEMM_PROJECT=<name>` を渡す。
- `AGENTS.md` や `CLAUDE.md` は使わない。

## コマンド

| コマンド | 動作 |
|---|---|
| `memm` | プロジェクトの一覧(最近使った順)。一番上に `+ create new`。カーソルは最近使ったプロジェクトから始まる。プロジェクトを選ぶと、`discuss` の続きを始める |
| `memm new`(`n`) | 新規作成 |
| `memm resume [name]`(`r`) | 開いて、次にすることを選ぶ。名前を省くと一覧から選ぶ |
| `memm prune`(`p`) | 一覧から複数選んで削除する |
| `memm discuss [補足]`、`memm apply [補足]`、`memm :<action> [補足]` | action を実行。`discuss` と `apply` のほかは `:` を付ける。`memm :` で一覧 |
| `memm discuss --recreate`、`memm apply --recreate` | 前の会話を忘れて、新しいエージェントで始める |
| `memm action add [name] [-d <説明>]` | action を追加。省いたものは順に聞く |
| `memm action edit [name]` | action を編集。名前を省くと一覧から選ぶ |
| `memm action rm <name>`、`ls` | action の削除、一覧 |
| `memm config` | 設定画面。一覧から選んで直す。値を空にすると既定値に戻る |
| `memm config ls` | 設定の一覧 |
| `memm config get / unset <key>`、`set <key> <value>` | 設定の表示、既定値に戻す、変更 |

### `memm new`

1. **name**: プロジェクト名。
2. **lookup**: エージェントに見に行かせるディレクトリ。候補は `lookup.roots` の直下。選ばなくてもよい。`lookup.roots` が空なら聞かない。
3. **聞き取り**: 聞き取り用のエージェントが、話した内容を README の本文に、ゴールを `goal` に書き取る。解釈、提案、調査はしない。聞き返しは、ゴールや意味、足すリポジトリの場所がどうしても分からないときだけ。見るリポジトリを足したいと言えば、`lookup` にも足す。両方が書かれて3秒たつと、自動で終了する。
4. README に指示がなければ、キーボードで入力させる。
5. ビューアーを開き、`discuss` を新規セッションで起動する。

### `memm resume`

エージェントはすぐには起動せず、次にすることを一覧から選ぶ。会話を終了した後の一覧と同じもの。

- `discuss`: 相談の続きをする。最初から選ばれているので、Enter だけでよい。
- `discuss --recreate`: 新しい相談相手に替える。前の会話には戻れない。
- `:refine`、`:review` と、自分で足した action: 実行し、終わったら `discuss` に戻る。
- `exit`: 終了する。
- `apply`: 変更を実行する。

選んだ後に、frontmatter の `files` を最新の内容に更新し、ビューアーを開いて起動する。

### 一覧の操作

- ↑↓ / Ctrl-P Ctrl-N で移動、Enter で決定、Esc / Ctrl-C でキャンセル。文字を打つと絞り込む(絞り込み中の Esc は、絞り込みを消す)。
- 複数選択では Space で切り替える。`lookup` で何も選ばずに Enter を押すと、押し間違いかもしれないので確かめる。もう一度押すと、選ばずに進む。
- 最終利用は、プロジェクト直下のファイルの最新の更新時刻。

### action

名前を付けたプロンプト。`~/.memm/<name>/` の配下で打つとそのプロジェクトで、それ以外では一覧から選んで実行する。README を読ませた後に action の内容を続ける。

最初から次の3つがある。それぞれ別のエージェントで動き、`memm new` の後に始まる議論も `discuss` で、`memm action edit discuss` で直した内容が使われる。

| action | 内容 |
|---|---|
| `memm discuss` | 相談相手になる。`lookup` のディレクトリの変更などの実作業はしない。成果物は、頼まれるのを待たずに `ARTIFACT.md` に書く |
| `memm :refine` | `NOTE.md` と `ARTIFACT.md` を推敲する。必要な情報は残し、いらない情報を落とす |
| `memm :review` | `NOTE.md` と `ARTIFACT.md` を、`lookup` の中身と照らし合わせてレビューする。ファイルは変更しない |
| `memm apply` | `ARTIFACT.md` に沿って、`lookup` のディレクトリの中身を変更する。全部終わっていれば、書かれたとおりか確かめる |

#### 会話の続き

- `discuss` と `apply` は、プロジェクトごとに会話を1つずつ覚え、次からはその続きを話す。`:` の付く action は、やり取りをせずに、別のエージェントが終わるまで進める(`agents.<name>.run`)。`claude` では、プロジェクトのディレクトリの中なら、ファイルの編集や削除が自動で許可される。その外のファイルは、読むことだけが許可される。ほかに許可が要る操作はできない。
- `--recreate` を付けると、覚えている会話を忘れて、新しく始める。`memm apply --recreate` は、別のエージェントに変更を確かめさせるのにも使える。エージェントが保存している会話の記録は消さない。
- `apply` は、続きのときも `ARTIFACT.md` を読み直して、依頼を最初からやる。`discuss` は、何も送らずに続きに戻る。
- 補足は、新しい会話ではプロンプトの後ろに付く。`discuss` の続きでは、補足だけを送る。
- `resume` のコマンドが3秒以内に失敗したら、続けられる会話がないとみなして、新しく始める。`agent` を変えたときも、新しく始める。

`:` の付く action は、ビューアーの上端のボタンで、`discuss` を開いたまま裏で実行できる。動いている間は `…` が付き、終わったら `✓`(失敗なら `✗`)を押して返事を読み、`copy` でコピーできる。議論の流れを引き継がせたいときは、エージェントの入力欄に `!memm :refine` のように打つ(`!` でコマンドを実行できるエージェントの場合)。新しいエージェントは起動せず、依頼文がその会話に出力されるので、議論の流れを引き継いだまま進められる。`apply` は、相談と実作業を分けるため、この使い方はできない。ビューアーの `running` から会話を終了して一覧で選ぶか、別のターミナルで `memm apply` を実行する。

どれも `memm action edit <name>` で書き換えられ、`memm action rm <name>` で最初の内容に戻る。

プロンプトは複数行で書ける。Enter で改行、Ctrl-S で保存、Esc でキャンセル(書きかけなら、もう一度押すと捨てる)。

## README の frontmatter

```yaml
---
goal: "新しい版に上げるか決めたい"     # 何のためか。聞き取りで書く
lookup:                            # 見に行くディレクトリ
  - path: "~/repos/memm"
    note: CLI 本体                 # 任意
files: ...                         # memm が管理する
---
```

- エージェントへの案内であり、許可や制限ではない。エージェントの権限の設定(auto mode など)とは関係しない。
- `goal`、`lookup`、本文は、直接編集してよい。`discuss` の会話で頼めば、エージェントも直す。`files` は、`memm resume` と action のたびに上書きされる。

## 設定

| キー | 既定値 | 内容 |
|---|---|---|
| `agent` | `claude` | 使うエージェントの名前 |
| `agents.<name>.new` | 下の表 | 新規起動のコマンド |
| `agents.<name>.resume` | 下の表 | 再開起動のコマンド |
| `agents.<name>.run` | `claude` だけ `claude --allowedTools Read,Grep,Glob --permission-mode acceptEdits -p` | やり取りをせずに終わる起動のコマンド。なければ、`:` の付く action も会話として始まり、ビューアーのボタンは出ない |
| `editor` | `web` | `web` は内蔵のビューアー。それ以外は `<editor> .` で開く(例: `code`) |
| `lookup.roots` | (空) | lookup の候補を探すディレクトリ。カンマ区切りで複数指定できる |
| `web.port` | `28417` | ビューアーのポート。使用中なら次の空きを使う |

| エージェント | new | resume |
|---|---|---|
| `claude` | `claude --session-id {session}` | `claude --resume {session}` |
| `kiro` | `kiro-cli chat` | `kiro-cli chat --resume` |
| `codex` | `codex` | `codex resume --last` |

- `agents.<name>.new` と `agents.<name>.resume` を `set` すれば、ほかのエージェントも使える。
- `{session}` は、memm が決めた会話の番号(UUID)に置き換わる。`new` と `resume` の両方にあると、`discuss` と `apply` の会話を別々に続けられる。
- `{session}` がないエージェントは、最後の会話にしか戻れない。そのため `discuss` は、直前の会話も `discuss` で、補足がないときだけ続きになり、`apply` はいつも新しく始まる。
- コマンドは空白で区切り、シェルを通さずに実行する。プロンプトは最後の引数として渡す。

## ビューアー

プロジェクト直下の `.md` をブラウザで読む。README を上に、その frontmatter を右に、残りのファイルをタブで下に置く。`TIMELINE.md` は、右下の時計のボタンで開く(新しいものが上)。画面の上端に、進行中の action を出す。エージェントが動いている間だけ動く。上端の `running` を2回押すと、エージェントだけを終了し、ターミナルで次を選べる。`discuss` を選べば元の相談に戻る。ビューアーは開いたまま。タイトルの左の `exit` を2回押すと、エージェントも memm も終了する。ターミナルで次を選んでいる間も使える。続きは、次に `memm resume` で開いたときに話せる。エージェントを普通に終了すれば、memm も終わる。memm が終わると、ブラウザのタブも閉じる。閉じられないブラウザでは、文書だけが残る。ファイルへの書き込みはしない。ファイルが変わると自動で更新される。

- 変換は `pulldown-cmark`。見た目は `assets/` の自前の CSS で決める。バイナリに埋め込み、外部からは読み込まない。
- `127.0.0.1` だけで待ち受け、`Host` ヘッダーを確かめる。終了の依頼は `Origin` ヘッダーも確かめ、ほかのサイトからの操作を断る。Markdown の中の生の HTML は文字として表示する。

## 開発

- 端末の表示は `ratatui` に揃える。色は `src/theme.rs` だけで決め、1つの色に1つの役割を持たせる。
- 一覧の前の空行は、`memm` と、次にすることを選ぶ一覧だけ。ほかでは入れない。
- 他の人が書いたファイルは、ライセンスが許していてもリポジトリに置かない。ライブラリは Cargo の依存として使う。
- frontmatter の `files` の文言は、意図して決めたもの。レビューやリファクタリングで変えない。変えるのは、作者が頼んだときだけ。

  ```yaml
  files:
    README.md: 人間用
    ARTIFACT.md: agent用。成果物はここに書く
    NOTE.md: agent用。メモ。まだ形になっていないもの
    TIMELINE.md: agent用。これまでの簡潔な履歴
  ```
- CI は `cargo fmt --check`、`cargo clippy`、`cargo test`。
- CLI の表示は英語。ただし、action の説明と、次にすることを選ぶ一覧の説明は日本語。エージェントに渡すプロンプトと README の雛形は日本語。

## 未実装

- `memm doc`(frontmatter のスキーマを表示)と `memm check`(検証)。今は未知のキーを無視する。
- 利用履歴の DB 記録。
- lookup の `note` の表示。

## 既知の問題

- `memm new` を聞き取りの途中で止めると、プロジェクトのディレクトリが残る。
- Claude Code の会話の中で `/clear` などを使って別の会話に移ると、次の `discuss` は元の会話に戻る。
- 同じプロジェクトの `discuss` を2つのターミナルで開くと、同じ会話を2か所で続けることになる。
- 別のターミナルで `apply` を実行すると、ビューアーの上端の action の名前は、先に開いた方でも `apply` になる。
- エージェントを `exec` しないシェルスクリプトで包むと、`running` から終了しても本体が残り、キー入力を取り合う。包むときは `exec` で起動する。
- ビューアーは、同じマシンにログインできる別の利用者からは守らない。
- 一部の絵文字(肌の色や家族など)を入力すると、カーソルの位置がずれる。

## 見送った案

- 作業中のリポジトリに `.memm` ファイルを置いて、`~/.memm/<name>` へ sync する案。
- Web エディタ。ビューアーは、あえてファイルに書き込まない。
- 自分で足した action の再開と、`-p` による1回きりの実行。
