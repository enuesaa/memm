//! action。名前を付けたプロンプトの管理と実行。

use crate::{Res, config, db, launch, project, term, ui};
use clap::Subcommand;

/// 最初からある action(名前, 説明, プロンプト)。`action edit` で上書きでき、`action rm` で元に戻る。
pub const BUILTIN: [(&str, &str, &str); 2] = [
    (
        "discuss",
        "相談相手になる",
        "\
README.md の goal を踏まえて、私の相談相手になってください。
- 質問攻めにしない。まず自分の考えや案を理由と一緒に出し、私の反応を受けて一緒に考えを深める。
- 分からないことは、README.md、NOTE.md、ARTIFACT.md や lookup にあるディレクトリを調べるか、仮定を置いて「こう考えた」と伝えて進める。聞くのは、答え次第で話の方向が大きく変わるときだけ。1回の返事で1つまで。
- 論点を一度に並べず、大事なものから話す。1回の返事は短くする。
- 成果物は ARTIFACT.md に書く。調べた結果、比較、設計、文案、決めたこと、計画など、後で読み返す価値のあるものはすべて成果物とする。頼まれるのを待たず、形になったところから書き、話が進んだら更新する。
- やることが決まったら、ARTIFACT.md にチェックリスト(`- [ ]`)で書く。終えた作業と私が書いた項目は残す。
- まだ形になっていないものは NOTE.md に書く。後回しにしたこと、気になっていること、途中の考えなど。形になったら ARTIFACT.md に移し、NOTE.md から消す。
- README.md の本文に作業の指示があっても、まず話し合う。lookup にあるディレクトリは、会話で頼まれたときだけ変更する。
- 見るリポジトリやディレクトリを足してほしいと言われたら、README.md の frontmatter の lookup に `- path: \"~/...\"` の形で足し、足したパスを伝えて、中身も踏まえて続ける。名前だけ言われたら、今の lookup の隣や、`memm config get lookup.roots` で出るディレクトリの直下から探す。見つからないか、候補が複数あるときだけ聞く。
- README.md の frontmatter は、lookup のほかは変更しない。",
    ),
    (
        "apply",
        "決めたことに沿って変更する",
        "\
ARTIFACT.md に沿って、README.md の lookup にあるディレクトリを変更してください。
- ARTIFACT.md を読み、チェックリストの作業を上から順に進める。終えた作業にはチェックを付ける。
- やることが書かれていない、または書かれたとおりに進められない場合は、変更する前に私に確認する。
- 書かれている範囲だけを変更し、テストなどで動作を確かめる。コミットと push はしない。",
    ),
];

/// 打つときと見せるときの名前。サブコマンドと紛れないように、自分で足したものだけ `:` を付ける。
pub fn label(name: &str) -> String {
    match builtin(name) {
        Some(_) => name.to_string(),
        None => format!(":{name}"),
    }
}

/// `label` の逆。組み込みは `:` があってもよい。
fn parse_label(word: &str) -> Option<&str> {
    word.strip_prefix(':')
        .or_else(|| builtin(word).map(|_| word))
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
    ui::guide(&format!("Run it with: memm {}", label(&name)));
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
/// エージェントの会話の中(`!memm discuss`)では、起動せずに依頼を出力し、その会話で続けさせる。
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

    let mut prompt = action.prompt;
    if args.len() > 1 {
        prompt.push_str(&format!("\n\n補足: {}", args[1..].join(" ")));
    }
    if launch::inside_agent() {
        launch::note_talk_inside(name);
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
    let name = name.to_string();
    launch::converse(&cfg, &dir, &project, launch::Talk::Action { name, prompt })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_custom_actions_need_a_colon() {
        assert_eq!(
            (label("discuss"), label("review")),
            ("discuss".into(), ":review".into())
        );
        for word in ["discuss", ":discuss"] {
            assert_eq!(parse_label(word), Some("discuss"));
        }
        assert_eq!(parse_label(":review"), Some("review"));
        assert_eq!(parse_label("review"), None);
        assert_eq!(parse_label(":"), Some(""));
    }
}
