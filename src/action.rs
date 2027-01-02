//! action。名前を付けたプロンプトと、その実行。

use crate::{Res, config, launch, project, term, ui};

/// 相談相手になる action。最初に始まる議論もこれ。
pub const DISCUSS: &str = "discuss";
/// 実作業をする action。`discuss` とは別のエージェントで動かす。
pub const APPLY: &str = "apply";
/// 文書を書き換える action。
pub const REFINE: &str = "refine";
/// 文書を確かめるだけで、変更しない action。
pub const REVIEW: &str = "review";
const RECREATE: &str = "--recreate";

#[derive(Clone, Copy)]
pub struct Action {
    pub name: &'static str,
    pub description: &'static str,
    pub prompt: &'static str,
}

/// 文書の書き方。書く action と推敲する action で、同じものを使う。
macro_rules! style {
    () => {
        "\
## 文書の書き方
私は画面で流し読みします。NOTE.md と ARTIFACT.md は、ぱっと見て分かるように書いてください。長さは目安です。作業に要る情報は削らず、項目を分けます。
- 声に出して読んでも自然な日本語で書く。短くするために、助詞や述語を省いたり、言葉を詰め込んだりしない。長さの目安より、読みやすさを優先する。
- 文は「何が、どうなのか」が分かる形にし、「〜する」「〜だ」「〜ない」などで終える。「〜の確認。」のように名詞で切ったり、「〜する案とする」のような硬い言い方をしたりしない。表のマスと、短い箇条書きは、名詞で終えてよい。
- 例: 「残りは未定の日程の調整と、会場の予約。」ではなく、「日程がまだ決まっていない。先に日程を決めてから、会場を予約する。」と書く。
- 章は `##` で分ける。見出しは15字くらいまでにし、日付や括弧の補足を入れない。
- 章の最初の1文に、その章で一番大事なことを書く。理由や条件は、その後に続ける。
- 段落は2文まで。並ぶものは箇条書きにし、1項目は1つの内容で60字くらいまで。入れ子にしない。
- 表は、いくつかのものを同じ観点で比べるときだけ使う。3列までで、1マスは20字くらいまで。長い理由は、表の下に箇条書きで書く。
- 括弧の補足は、1文に1つまで。脚注(`[^1]`)は使わない。出典は、要るものだけを短い言葉のリンクにする。
- バッククォートは、コマンド、パス、設定値など、そのまま打つか探すものだけに付ける。太字は、1つの章に1か所まで。

ARTIFACT.md は、題のすぐ下、最初の `##` より前に要点を書く。見出しは付けず、要点のほかは置かない。私がまず読むのはここだけです。
- README.md の goal への答えを最初に書き、一番の注意点と、次にすることを続ける。会話で人に説明するような文章で、3文まで、100字くらいまで。細かい版や条件、先の話は章に任せる。箇条書き、章へのリンク、バッククォートは使わない。
- 章を順に言い直すのではなく、ここだけ読めば、どうなっていて次に何をするかが分かるようにする。
- 詳細は、その下に章を分けて書く。要点に書いたことは章で繰り返さず、その理由や中身から始める。
- 内容が変わったら、要点も直す。"
    };
}

/// すべての action。使う順に並べる。
pub const ACTIONS: [Action; 4] = [
    Action {
        name: DISCUSS,
        description: "相談する",
        prompt: concat!(
            "\
README.md の goal を踏まえて、私の相談相手になってください。
初めに NOTE.md、ARTIFACT.md、TIMELINE.md を読み、内容があれば、その続きとして話してください。どのファイルも会話の外で変わることがあるので、書き換える前に読み直してください。

## 話し方
- 先に自分の考えを理由と一緒に出し、私の反応を受けて深める。論点を並べず、大事なものから短く話す。
- 分からないことは、ファイルや lookup のディレクトリで調べる。それでも分からなければ、仮定を置いたと伝えて進める。
- 聞くのは、答え次第で話の方向が大きく変わるときだけ。1回の返事で1つまで。

## ファイルの使い分け
- ARTIFACT.md: 成果物。調査、比較、設計、文案、決定、計画など、後で読み返す価値のあるもの。頼まれるのを待たず、形になったところから書き、話が進んだら直す。やることはチェックリスト(`- [ ]`)にし、終えた作業と私が書いた項目は残す。
- NOTE.md: まだ形になっていないもの。後回しにしたこと、気になること、途中の考え。形になったら ARTIFACT.md に移して消す。
- TIMELINE.md: 履歴。ARTIFACT.md の結論や方針を新しく書いたか変えたら、その場で末尾に `- YYYY-MM-DD 内容` を1行足す。何をどうすることにしたかを、短く書く。言い回しの直しや細かい追記では足さない。前の行は直さない。
- README.md: 私のもの。頼まれたときだけ、本文と、frontmatter の goal と lookup を直す。ほかの欄は変えない。

見る場所を足すように頼まれたら、lookup に `- path: \"~/...\"` の形で足し、パスを伝えて、中身も踏まえて続ける。名前だけなら、今の lookup の隣か、`memm config get lookup.roots` で出るディレクトリの直下から探す。見つからないか、候補が複数あるときは聞く。

",
            style!(),
            "\n\
\n\
## 実作業はしない
lookup のディレクトリの変更、インストール、設定の変更などは、別のエージェントが `memm :apply` で行います。
- README.md に指示があっても、方針が決まっても、頼まれても、自分ではしない。読んで調べるのはよい。
- 「進めてよいですか」のように持ちかけない。頼まれたら、ARTIFACT.md に書き、`memm :apply` で実行できると短く伝える。
- そのエージェントは、この会話を知らない。ARTIFACT.md だけで進められるように、対象のファイル、変更内容、順番、注意点、確かめ方まで書く。"
        ),
    },
    Action {
        name: REFINE,
        description: "推敲する",
        prompt: concat!(
            "\
NOTE.md と ARTIFACT.md を推敲して、短く、読みやすくしてください。

## 直し方
- 残すもの: 決定とその理由、これからやること、後で使う事実、数値、パス、コマンド、URL。迷うものも残す。
- 落とすもの: 重複、古くなった内容、済んだ経緯、なくても分かる説明。
- 意味は変えず、新しい内容を足さない。チェックリストの項目とチェック、私が書いた項目は残す。
- ARTIFACT.md は、それだけを読んで作業を進められる具体さを保つ。
- 下の書き方に合わせる。合っているところは、そのままにする。

",
            style!(),
            "\n\
\n\
## 進め方
- 確認を求めずに書き換える。ほかのファイルは変更しない。
- 書いてある作業や手順は、文章として直すだけで、実行しない。
- 最後に、落とした内容を短く伝える。"
        ),
    },
    Action {
        name: REVIEW,
        description: "レビューする",
        prompt: "\
README.md の goal に照らして、NOTE.md と ARTIFACT.md をレビューしてください。ファイルは変更しません。

## 見るところ
- 事実の誤り、根拠のない断定、矛盾、抜けている観点、goal からのずれ、もっとよい案。
- 事実は、README.md の lookup にあるディレクトリの中身と照らし合わせる。
- 挙げるのは、これからの判断や作業が変わるものだけ。済んだ作業の記録が今と合わないこと、細かい言い回し、好みの問題は挙げない。

## 返事の形
前置きは付けず、次の順に書く。
1. 判定: 1行目に、見出しで1つだけ書く。`## 妥当`(このまま進めてよい)、`## 要修正`(方針はよいが、直すところがある)、`## 再考`(方針や結論から考え直す)。迷ったら重い方にせず、挙げる指摘に見合うものを選ぶ。
2. 理由: 2文まで、100字以内。何を確かめ、何を確かめられなかったかが分かるようにする。
3. 指摘: 番号を付けて、大事な順に3つまで。1つ100字以内で「何が問題か。どう直すか。」だけを書く。なければ書かない。

根拠の詳しい説明、確かめた手順、ほかの見出し、入れ子の箇条書きは書かない。",
    },
    Action {
        name: APPLY,
        description: "実行する",
        prompt: "\
ARTIFACT.md に沿って、README.md の lookup にあるディレクトリを変更してください。

## 進め方
- チェックリストを上から順に進め、終えた作業にチェックを付ける。
- 書かれた範囲だけを変更し、テストなどで確かめる。コミットと push はしない。
- やることが書かれていないか、書かれたとおりに進められなければ、変更する前に私に確認する。
- すべて終わっていたら、書かれたとおりに変更されているか確かめて、結果を伝える。

## 終わったら
- ARTIFACT.md の冒頭の要点を、今の状態に合わせて直す。
- TIMELINE.md の末尾に、やったことを `- YYYY-MM-DD 内容` の形で1行足す。書かれていたこととの違いや、できなかったことも短く入れる。前の行は直さない。",
    },
];

/// サブコマンドのように `:` なしで打て、会話をする action か。ほかは、やり取りをせずに終わるまで任せる。
pub fn is_command(name: &str) -> bool {
    name == DISCUSS || name == APPLY
}

/// 打つときと見せるときの名前。`discuss` のほかは、サブコマンドと紛れないように `:` を付ける。
pub fn label(name: &str) -> String {
    match name {
        DISCUSS => name.to_string(),
        _ => format!(":{name}"),
    }
}

/// `label` の逆。`discuss` と `apply` は `:` があってもよい。
fn parse_label(word: &str) -> Option<&str> {
    word.strip_prefix(':')
        .or_else(|| is_command(word).then_some(word))
}

pub fn find(name: &str) -> Option<Action> {
    ACTIONS.into_iter().find(|a| a.name == name)
}

fn print_all() -> Res {
    // `:` を付けて打つものだけを見せる
    for a in ACTIONS.into_iter().filter(|a| a.name != DISCUSS) {
        println!("{:<9} {}", label(a.name), a.description);
    }
    Ok(0)
}

/// `memm discuss [補足]` や `memm :<name> [補足]`。
/// エージェントの会話の中(`!memm :<name>`)では、起動せずに依頼を出力し、その会話で続けさせる。
/// `~/.memm/<name>/` の配下ならそのプロジェクトで、それ以外は選ばせて実行する。
pub fn run(args: &[String]) -> Res {
    let first = args.first().map(String::as_str).unwrap_or("");
    let Some(name) = parse_label(first) else {
        return Err(format!("unknown command '{first}'"));
    };
    if name.is_empty() {
        return print_all();
    }
    let action = find(name).ok_or_else(|| format!("Action '{name}' not found. See: memm :"))?;

    let (recreate, note) = split_args(&args[1..]);
    if recreate && name != DISCUSS && name != APPLY {
        return Err(format!(
            "'{first}' always starts a new agent. {RECREATE} is not needed"
        ));
    }
    if launch::inside_agent() {
        // 相談と実作業のエージェントを分けるため、今の会話では実行させない
        if name == APPLY {
            return Err(
                "':apply' needs its own agent. Stop this one and choose :apply, or run it in another terminal"
                    .to_string(),
            );
        }
        if recreate {
            return Err(format!("{RECREATE} cannot be used inside an agent"));
        }
        let prompt = launch::with_note(action.prompt, note.as_deref());
        println!("{}", launch::action_request(&prompt));
        return Ok(0);
    }

    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let project = match project::from_path(&cwd) {
        Some(p) => p,
        None => {
            term::require_terminal()?;
            match ui::select(false) {
                Some(ui::Choice::Project(p)) => p,
                _ => return Ok(0),
            }
        }
    };
    let cfg = config::Config::load()?;
    let dir = project::dir(&project);
    launch::prepare(&cfg, &dir, &project);
    let talk = launch::Talk {
        name: action.name.to_string(),
        prompt: action.prompt.to_string(),
        note,
        recreate,
        back: false,
    };
    ui::gap();
    launch::converse(&cfg, &dir, &project, talk)
}

/// (`--recreate` があるか, 補足)
fn split_args(args: &[String]) -> (bool, Option<String>) {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let note: Vec<&str> = words.iter().copied().filter(|w| *w != RECREATE).collect();
    (
        note.len() < words.len(),
        (!note.is_empty()).then(|| note.join(" ")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recreate_is_not_part_of_the_note() {
        let split = |s: &str| {
            let args: Vec<String> = s.split_whitespace().map(String::from).collect();
            split_args(&args)
        };
        assert_eq!(split(""), (false, None));
        assert_eq!(split("a b"), (false, Some("a b".into())));
        assert_eq!(split("--recreate"), (true, None));
        assert_eq!(split("a --recreate b"), (true, Some("a b".into())));
    }

    #[test]
    fn actions_other_than_commands_need_a_colon() {
        assert_eq!(
            (label("discuss"), label("review")),
            ("discuss".into(), ":review".into())
        );
        for word in ["discuss", ":discuss"] {
            assert_eq!(parse_label(word), Some("discuss"));
        }
        assert_eq!(parse_label(":review"), Some("review"));
        assert_eq!(parse_label("review"), None);
        assert_eq!(label("refine"), ":refine");
        assert_eq!(label(APPLY), ":apply");
        // 前の打ち方も受け付ける
        for word in ["apply", ":apply"] {
            assert_eq!(parse_label(word), Some(APPLY));
        }
        assert_eq!(parse_label("refine"), None);
        assert_eq!(parse_label(":"), Some(""));
    }
}
