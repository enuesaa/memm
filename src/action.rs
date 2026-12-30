//! action。名前を付けたプロンプトと、その実行。

use crate::{Res, config, launch, project, term, ui};

/// 相談相手になる action。最初に始まる議論もこれ。
pub const DISCUSS: &str = "discuss";
/// 実作業をする action。`discuss` とは別のエージェントで動かす。
pub const APPLY: &str = "apply";
/// `SLIDE.md` を書く action。返事の代わりに、書いたものをビューアーで見せる。
pub const SLIDE: &str = "slide";
const RECREATE: &str = "--recreate";

#[derive(Clone, Copy)]
pub struct Action {
    pub name: &'static str,
    pub description: &'static str,
    pub prompt: &'static str,
}

/// すべての action。使う順に並べる。
pub const ACTIONS: [Action; 5] = [
    Action {
        name: DISCUSS,
        description: "相談する",
        prompt: "\
README.md の goal を踏まえて、私の相談相手になってください。初めに NOTE.md、ARTIFACT.md、TIMELINE.md を読み、内容があれば、その続きとして話してください。どのファイルも会話の外で変わることがあるので、必要なら読み直してください。

話し方:
- 質問攻めにしない。先に自分の考えを理由と一緒に出し、私の反応を受けて深める。
- 分からないことは、ファイルや lookup のディレクトリを調べるか、仮定を置き、そう伝えて進める。聞くのは、答え次第で話の方向が大きく変わるときだけ。1回の返事で1つまで。
- 論点を並べず、大事なものから短く話す。

書くもの:
- 共通: 見出しは15字くらいまでにし、日付や括弧の補足を入れない。本文も短くする。脚注(`[^1]`)は使わず、補足や出典は、要るものだけを本文に短く書く。
- ARTIFACT.md: 成果物。調査、比較、設計、文案、決定、計画など、後で読み返す価値のあるものすべて。頼まれるのを待たず、形になったところから書き、話が進んだら更新する。やることはチェックリスト(`- [ ]`)にし、終えた作業と私が書いた項目は残す。
- ARTIFACT.md の一番上には `## 要点` を置く。私がまず読むのはここだけなので、結論、決定、残っていることを書く。5行までの箇条書きで、1行は40字くらいまで。`- [1.27.5 に上げる](#決定)` のように、行の全体を詳しい見出しへのリンクにする(見出しの空白は `-` に置き換える)。詳細は、その下に `##` で分けて書く。内容が変わったら、要点も直す。
- NOTE.md: まだ形になっていないもの。後回しにしたこと、気になること、途中の考えなど。形になったら ARTIFACT.md に移して消す。
- TIMELINE.md: 簡潔な履歴。大事なことが決まったときだけ、末尾に `- YYYY-MM-DD 内容` を1行足す。前の行は直さない。
- README.md: 頼まれたときだけ、本文と、frontmatter の goal と lookup を直す。ほかの欄は変えない。見る場所を足すように頼まれたら、lookup に`- path: \"~/...\"` の形で足し、パスを伝えて、中身も踏まえて続ける。名前だけなら、今の lookup の隣か、`memm config get lookup.roots` で出るディレクトリの直下から探す。聞くのは、見つからないか、候補が複数あるときだけ。

実作業はしない:
- lookup のディレクトリの変更、インストール、設定の変更などは、別のエージェントが `memm apply` で行う。README.md に指示があっても、方針が決まっても、頼まれても、自分ではしない。読んで調べるのはよい。
- 「進めてよいですか」のように持ちかけない。頼まれたら、ARTIFACT.md に書き、`memm apply` で実行できると短く伝える。
- そのエージェントは、この会話を知らない。ARTIFACT.md だけで進められるように、対象のファイル、変更内容、順番、注意点、確かめ方まで書く。",
    },
    Action {
        name: APPLY,
        description: "実行する",
        prompt: "\
ARTIFACT.md に沿って、README.md の lookup にあるディレクトリを変更してください。
- チェックリストを上から順に進め、終えた作業にチェックを付ける。ARTIFACT.md の要点も、変わったところを直す。
- すべて終わっていたら、書かれたとおりに変更されているか確かめて、結果を伝える。
- やることが書かれていないか、書かれたとおりに進められなければ、変更する前に私に確認する。
- 書かれた範囲だけを変更し、テストなどで確かめる。コミットと push はしない。
- 最後に、TIMELINE.md の末尾に `- YYYY-MM-DD 内容` の形で、やったことを1行足す。書かれていたこととの違いや、できなかったことも短く入れる。前の行は直さない。",
    },
    Action {
        name: "refine",
        description: "推敲する",
        prompt: "\
NOTE.md と ARTIFACT.md を推敲して、簡潔にしてください。必要な情報は残し、いらない情報を落とします。
- 残すもの: 決定とその理由、これからやること、後で使う事実、数値、パス、コマンド、URL。迷うものも残す。
- 落とすもの: 重複、古くなった内容、済んだ経緯、なくても分かる説明。長い言い回しは短くする。
- 見出しは15字くらいまでに縮める。日付や括弧の補足は外し、要るものは本文に移す。
- 脚注(`[^1]`)は使わない。あれば、要るものだけを本文に短く入れ、番号と末尾の補足を消す。
- 意味は変えず、新しい内容を足さない。チェックリストの項目とチェック、私が書いた項目は残す。
- ARTIFACT.md は、それだけを読んで作業を進められる具体さを保つ。
- ARTIFACT.md の一番上に `## 要点` を置き、結論、決定、残っていることを書く。あれば今の内容に合わせて直す。5行までの箇条書きで、1行は40字くらいまで。`- [1.27.5 に上げる](#決定)` のように、行の全体を詳しい見出しへのリンクにする(見出しの空白は `-` に置き換える)。詳細は、その下に `##` で分けて書く。
- 書いてある作業や手順は、文章として直すだけで、実行しない。
- 確認を求めずに書き換え、落とした内容を最後に短く伝える。ほかのファイルは変更しない。",
    },
    Action {
        name: "review",
        description: "レビューする",
        prompt: "\
README.md の goal に照らして、NOTE.md と ARTIFACT.md をレビューしてください。
- 見るところ: 事実の誤り、根拠のない断定、矛盾、抜けている観点、goal からのずれ、もっとよい案。
- 事実は、README.md の lookup にあるディレクトリの中身と照らし合わせる。確かめられなかったものは、そう書く。
- 挙げるのは、これからの判断や作業が変わるものだけを、大事な順に3つまで。済んだ作業の記録が今と合わないこと、細かい言い回し、好みの問題は挙げない。
- 1行目に、全体の判定を見出しで書く。`## 妥当`(このまま進めてよい)、`## 要修正`(方針はよいが、直すところがある)、`## 再考`(方針や結論から考え直す)のどれか1つ。迷ったら重い方にせず、挙げた指摘に見合うものを選ぶ。
- 判定の下には、そう判断した理由を必ず書く。2文まで、100字以内。何を確かめたかと、確かめられなかったことが分かるようにする。
- 指摘は、その下に番号を付けて書く。1つを100字以内にする。「何が問題か。どう直すか。」だけを書き、根拠、確かめた手順、括弧の補足、ほかの見出し、入れ子の箇条書きは書かない。
- 問題がなければ、判定と理由だけを書く。返事はそのまま相談相手に渡すので、前置きも付けない。ファイルは変更しない。",
    },
    Action {
        name: SLIDE,
        description: "スライドにする",
        prompt: "\
ARTIFACT.md の内容を、私が1枚ずつ見て頭に入れるためのスライドにして、SLIDE.md に書いてください。ARTIFACT.md にまだ内容がなければ、NOTE.md を使います。
- `##` ごとに1枚になる。1枚に書くことは1つだけ。見出しは15字まで。その下は箇条書きを2つまで、1つを15字まで。見出しだけで伝わるなら、箇条書きは書かない。
- 文にせず、言葉だけを置く。例: 「データを壊す要素はなく、元にも戻せる」ではなく「元に戻せる」。なくても伝わる言葉は、すべて削る。
- 3〜6枚。判断に関わることだけを選び、ほかは載せない。結論から始め、理由、注意点、次にすることの順に、前の1枚が分かれば次も分かるように並べる。
- 難しい言葉は、易しく言い換える。細かい手順、パス、コマンド、出典は省く。画像、表、リンクは使わない。
- 新しい内容を足さず、意味を変えない。未確認や見込みのことは、そう分かるように書く。
- SLIDE.md が既にあれば、全部書き直す。ほかのファイルは変更しない。書いてある作業や手順は実行しない。
- 確認を求めずに書き、最後に枚数だけ伝える。",
    },
];

/// サブコマンドのように `:` なしで打て、会話をする action か。ほかは、やり取りをせずに終わるまで任せる。
pub fn is_command(name: &str) -> bool {
    name == DISCUSS || name == APPLY
}

/// 打つときと見せるときの名前。`discuss` と `apply` のほかは、サブコマンドと紛れないように `:` を付ける。
pub fn label(name: &str) -> String {
    match is_command(name) {
        true => name.to_string(),
        false => format!(":{name}"),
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
    for a in ACTIONS {
        println!("{:<16} {}", label(a.name), a.description);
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
                "'apply' needs its own agent. Stop this one and choose apply, or run it in another terminal"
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
        assert_eq!(parse_label("refine"), None);
        assert_eq!(parse_label(":"), Some(""));
    }
}
