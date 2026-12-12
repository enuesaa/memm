# memm

- Claude Code が生成するファイルが散らばりがちなのでそれを解決したい
- いわゆる Home Repo パターン的な
- ~/.memm/<name> にプロジェクトディレクトリを作成
  - プロジェクトディレクトリを起点に各リポジトリのファイルをいじるイメージ

```bash
### memm コマンドで現在存在するプロジェクト一覧が表示される。矢印キーで選択し移動できる(sub shell)
memm

### memm <name> で新たにプロジェクトを作成できる。name は小文字英数-を想定
memm <name>
```

## feature plan
- リポジトリ直下で作業するのと ~/.memm/<name> に移動して作業するのとでは何が違うのだろう
  - 判断が難しいと思った
  - 最初のアイデアの方が良いのかもしれない
    - .memm ファイルがあったら更新。~/.memm/<name> へsyncするイメージ
    - .memm ファイルがなかったら新規作成。mkdir ~/.memm/<name> して sync
    - sync対象はgit管理下では差分だけ。git管理外ではファイル全部
    - .memm ファイルには <name> をかく
    - memm ls で過去作ってきた memory をさがして open できるイメージ
    - memm restore で再適用。復元できる
