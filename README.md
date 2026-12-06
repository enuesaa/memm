# memm

- 書き途中のファイルを記録できるCLIツール
- memm コマンド
  - .memm ファイルがあったら更新。~/.memm/<name> へsyncするイメージ
  - .memm ファイルがなかったら新規作成。mkdir ~/.memm/<name> して sync
    - このsync対象はgit管理下では差分だけ。git管理外ではファイル全部
    - コマンドを実行したらカレントディレクトリのファイル(もしくは差分)は全部消えるイメージ
- .memm ファイルには <name> をかく
- memm ls で過去作ってきた memory をさがして open できるイメージ
- memm restore で再適用。復元できる
