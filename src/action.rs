//! action。名前を付けたプロンプトの管理と実行。

use crate::{Res, config, db, launch, project, term, ui};
use clap::Subcommand;

/// 相談相手になる action。最初に始まる議論もこれ。
pub const DISCUSS: &str = "discuss";
/// 実作業をする action。`discuss` とは別のエージェントで動かす。
pub const APPLY: &str = "apply";
const RECREATE: &str = "--recreate";

/// 最初からある action(名前, 説明, プロンプト)。`action edit` で上書きでき、`action rm` で元に戻る。
pub const BUILTIN: [(&str, &str, &str); 4] = [
    (
        DISCUSS,
        "相談する",
        "\
README.md の goal を踏まえて、私の相談相手になってください。初めに NOTE.md、ARTIFACT.md、TIMELINE.md を読み、内容があれば、その続きとして話してください。どのファイルも会話の外で変わることがあるので、必要なら読み直してください。

話し方:
- 質問攻めにしない。先に自分の考えを理由と一緒に出し、私の反応を受けて深める。
- 分からないことは、ファイルや lookup のディレクトリを調べるか、仮定を置き、そう伝えて進める。聞くのは、答え次第で話の方向が大きく変わるときだけ。1回の返事で1つまで。
- 論点を並べず、大事なものから短く話す。

書くもの:
- ARTIFACT.md: 成果物。調査、比較、設計、文案、決定、計画など、後で読み返す価値のあるものすべて。頼まれるのを待たず、形になったところから書き、話が進んだら更新する。やることはチェックリスト(`- [ ]`)にし、終えた作業と私が書いた項目は残す。
- NOTE.md: まだ形になっていないもの。後回しにしたこと、気になること、途中の考えなど。形になったら ARTIFACT.md に移して消す。
- TIMELINE.md: 簡潔な履歴。大事なことが決まったときだけ、末尾に `- YYYY-MM-DD 内容` を1行足す。前の行は直さない。
- README.md: 頼まれたときだけ、本文と、frontmatter の goal と lookup を直す。ほかの欄は変えない。見る場所を足すように頼まれたら、lookup に`- path: \"~/...\"` の形で足し、パスを伝えて、中身も踏まえて続ける。名前だけなら、今の lookup の隣か、`memm config get lookup.roots` で出るディレクトリの直下から探す。聞くのは、見つからないか、候補が複数あるときだけ。

実作業はしない:
- lookup のディレクトリの変更、インストール、設定の変更などは、別のエージェントが `memm apply` で行う。README.md に指示があっても、方針が決まっても、頼まれても、自分ではしない。読んで調べるのはよい。
- 「進めてよいですか」のように持ちかけない。頼まれたら、ARTIFACT.md に書き、`memm apply` で実行できると短く伝える。
- そのエージェントは、この会話を知らない。ARTIFACT.md だけで進められるように、対象のファイル、変更内容、順番、注意点、確かめ方まで書く。",
    ),
    (
        APPLY,
        "実行する",
        "\
ARTIFACT.md に沿って、README.md の lookup にあるディレクトリを変更してください。
- チェックリストを上から順に進め、終えた作業にチェックを付ける。
- すべて終わっていたら、書かれたとおりに変更されているか確かめて、結果を伝える。
- やることが書かれていないか、書かれたとおりに進められなければ、変更する前に私に確認する。
- 書かれた範囲だけを変更し、テストなどで確かめる。コミットと push はしない。
- 最後に、TIMELINE.md の末尾に `- YYYY-MM-DD 内容` の形で、やったことを1行足す。書かれていたこととの違いや、できなかったことも短く入れる。前の行は直さない。",
    ),
    (
        "refine",
        "推敲する",
        "\
NOTE.md と ARTIFACT.md を推敲して、簡潔にしてください。必要な情報は残し、いらない情報を落とします。
- 残すもの: 決定とその理由、これからやること、後で使う事実、数値、パス、コマンド、URL。迷うものも残す。
- 落とすもの: 重複、古くなった内容、済んだ経緯、なくても分かる説明。長い言い回しは短くする。
- 意味は変えず、新しい内容を足さない。チェックリストの項目とチェック、私が書いた項目は残す。
- ARTIFACT.md は、それだけを読んで作業を進められる具体さを保つ。
- 書いてある作業や手順は、文章として直すだけで、実行しない。
- 確認を求めずに書き換え、落とした内容を最後に短く伝える。ほかのファイルは変更しない。",
    ),
    (
        "review",
        "レビューする",
        "\
README.md の goal に照らして、NOTE.md と ARTIFACT.md をレビューしてください。
- 見るところ: 事実の誤り、根拠のない断定、矛盾、抜けている観点、goal からのずれ、もっとよい案。
- 事実は、README.md の lookup にあるディレクトリの中身と照らし合わせる。確かめられなかったものは、そう書く。
- 大事な順に番号を付け、どこが、なぜ問題で、どうするとよいかを短く書く。細かい言い回しや好みの問題は挙げない。問題がなければ、ないとだけ書く。
- 返事はそのまま相談相手に渡すので、前置きを付けず、指摘だけを書く。ファイルは変更しない。",
    ),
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

pub fn builtin(name: &str) -> Option<db::Action> {
    let (name, description, prompt) = BUILTIN.into_iter().find(|(n, _, _)| *n == name)?;
    Some(db::Action {
        name: name.to_string(),
        description: description.to_string(),
        prompt: prompt.to_string(),
    })
}

#[derive(Subcommand)]
pub enum ActionCmd {
    /// Add an action
    Add {
        name: Option<String>,
        #[arg(short, long)]
        description: Option<String>,
    },
    /// Edit an action (pick from the list without a name)
    Edit { name: Option<String> },
    /// List actions
    Ls,
    /// Remove an action (a built-in one is reset to its default)
    Rm { name: String },
}

pub fn manage(cmd: ActionCmd) -> Res {
    let db = db::Db::open()?;
    match cmd {
        ActionCmd::Add { name, description } => add(&db, name, description)?,
        ActionCmd::Edit { name } => edit(&db, name)?,
        ActionCmd::Ls => return print_all(&db),
        ActionCmd::Rm { name } => {
            let removed = db.remove_action(&name)?;
            match (removed, builtin(&name).is_some()) {
                (true, true) => println!("Reset '{name}' to default"),
                (true, false) => println!("Removed '{name}'"),
                (false, true) => {
                    return Err(format!("'{name}' is built-in and cannot be removed"));
                }
                (false, false) => return Err(format!("Action '{name}' not found")),
            }
        }
    }
    Ok(0)
}

fn add(db: &db::Db, name: Option<String>, description: Option<String>) -> Result<(), String> {
    if let Some(name) = &name {
        db::validate_action_name(name)?;
        if db.get_action(name)?.is_some() {
            return Err(format!(
                "Action '{name}' already exists. Use: memm action edit {name}"
            ));
        }
    }
    term::require_terminal()?;
    let Some(name) = name.or_else(ui::ask_action_name) else {
        return Ok(());
    };
    let Some(description) = description.or_else(|| ui::ask_description("")) else {
        return Ok(());
    };
    let Some(prompt) = ui::ask_prompt("") else {
        return Ok(());
    };
    db.upsert_action(&name, &description, &prompt)?;
    ui::done(&format!("added {name}"));
    ui::guide(&format!("memm {}", label(&name)));
    Ok(())
}

fn edit(db: &db::Db, name: Option<String>) -> Result<(), String> {
    let action = match name {
        Some(name) => db
            .get_action(&name)?
            .ok_or_else(|| format!("Action '{name}' not found"))?,
        None => {
            let mut actions = db.list_actions()?;
            term::require_terminal()?;
            let Some(i) = ui::select_action(&actions) else {
                return Ok(());
            };
            actions.swap_remove(i)
        }
    };
    term::require_terminal()?;
    ui::detail("name", &action.name);
    let Some(description) = ui::ask_description(&action.description) else {
        return Ok(());
    };
    let Some(prompt) = ui::ask_prompt(&action.prompt) else {
        return Ok(());
    };
    db.upsert_action(&action.name, &description, &prompt)?;
    ui::done(&format!("updated {}", action.name));
    Ok(())
}

fn print_all(db: &db::Db) -> Res {
    for a in db.list_actions()? {
        println!("{:<16} {}", label(&a.name), term::plain(&a.description));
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
    let db = db::Db::open()?;
    if name.is_empty() {
        return print_all(&db);
    }
    let action = db
        .get_action(name)?
        .ok_or_else(|| format!("Action '{name}' not found. See: memm :"))?;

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
        launch::note_talk_inside(name);
        let prompt = launch::with_note(&action.prompt, note.as_deref());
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
        name: action.name,
        prompt: action.prompt,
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
