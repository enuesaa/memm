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
- memm restore で再適用。復元できる
