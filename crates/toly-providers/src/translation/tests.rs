use super::*;
use toly_core::ModelBucket;

fn words(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

fn unmapped(_: &str) -> Option<String> {
    None
}

#[test]
fn the_model_an_opencode_run_asks_for_is_read_without_its_variant() {
    for (args, model) in [
        (
            &["run", "-m", "opencode-go/kimi", "fix it"][..],
            Some("opencode-go/kimi"),
        ),
        (
            &["run", "--model=openrouter/meta:free#high", "fix it"][..],
            Some("openrouter/meta:free"),
        ),
        (&["run", "fix it"][..], None),
        (&["-c"][..], None),
        // After `--` it is part of the message.
        (&["run", "--", "-m", "opencode-go/kimi"][..], None),
    ] {
        let asked = model_asked_for(ProviderKind::Opencode, &words(args));
        assert_eq!(asked.as_ref().map(ModelBucket::as_str), model, "{args:?}");
    }
}

fn carried(from: ProviderKind, to: ProviderKind, args: &[&str]) -> Translation {
    translate(from, to, &words(args), &unmapped)
}

fn lost(translation: &Translation) -> Vec<(&str, LossKind)> {
    translation
        .losses
        .iter()
        .map(|loss| (loss.what.as_str(), loss.kind))
        .collect()
}

const CLIS: [ProviderKind; 5] = [
    ProviderKind::Claude,
    ProviderKind::Codex,
    ProviderKind::Copilot,
    ProviderKind::Agy,
    ProviderKind::Opencode,
];

/// A headless prompt and an interactive one, as each CLI words them.
fn prompts(provider: ProviderKind) -> (Vec<&'static str>, Vec<&'static str>) {
    match provider {
        ProviderKind::Claude => (vec!["-p", "--", "fix it"], vec!["--", "fix it"]),
        ProviderKind::Codex => (vec!["exec", "--", "fix it"], vec!["--", "fix it"]),
        ProviderKind::Copilot => (vec!["--prompt=fix it"], vec!["--interactive=fix it"]),
        ProviderKind::Agy => (vec!["--print=fix it"], vec!["--prompt-interactive=fix it"]),
        ProviderKind::Opencode => (vec!["run", "fix it"], vec!["--prompt=fix it"]),
    }
}

#[test]
fn a_prompt_crosses_every_pair_of_clis_headless_or_not() {
    for from in CLIS {
        for to in CLIS.into_iter().filter(|to| *to != from) {
            let (source, target) = (prompts(from), prompts(to));
            for (args, expected) in [(source.0, target.0), (source.1, target.1)] {
                let translation = carried(from, to, &args);

                assert_eq!(translation.args, words(&expected), "{from} to {to}");
                assert_eq!(translation.losses, Vec::new(), "{from} to {to}");
            }
        }
    }
}

#[test]
fn the_same_provider_and_no_arguments_pass_as_they_are() {
    let odd = ["--anything", "at all", "-p"];
    let same = carried(ProviderKind::Codex, ProviderKind::Codex, &odd);
    assert_eq!((same.args, same.losses), (words(&odd), Vec::new()));
    let none = carried(ProviderKind::Agy, ProviderKind::Claude, &[]);
    assert_eq!(none, Translation::default());
}

#[test]
fn the_same_letter_is_read_as_each_cli_means_it() {
    let codex = carried(
        ProviderKind::Codex,
        ProviderKind::Claude,
        &["-p", "work", "-c", "model=x", "hello"],
    );
    assert_eq!(codex.args, words(&["--", "hello"]));
    assert_eq!(
        lost(&codex),
        [
            ("-p work", LossKind::Unknown),
            ("-c model=x", LossKind::Unknown)
        ]
    );

    let claude = carried(
        ProviderKind::Claude,
        ProviderKind::Codex,
        &["-p", "-c", "hello"],
    );
    assert_eq!(claude.args, words(&["exec", "--", "hello"]));
    assert_eq!(lost(&claude), [("-c", LossKind::Session)]);
}

#[test]
fn what_widens_or_restricts_is_never_carried_and_is_told_apart() {
    let claude = carried(
        ProviderKind::Claude,
        ProviderKind::Codex,
        &[
            "--dangerously-skip-permissions",
            "--disallowedTools",
            "Bash",
            "Edit",
            "--add-dir=/tmp",
            "--permission-mode",
            "bypassPermissions",
            "--restricted",
        ],
    );
    assert_eq!(claude.args, Vec::<String>::new());
    assert_eq!(
        lost(&claude),
        [
            ("--dangerously-skip-permissions", LossKind::Widens),
            ("--disallowedTools Bash Edit", LossKind::Restricts),
            ("--add-dir=/tmp", LossKind::Widens),
            ("--permission-mode bypassPermissions", LossKind::Widens),
            ("--restricted", LossKind::Restricts),
        ]
    );

    let codex = carried(
        ProviderKind::Codex,
        ProviderKind::Opencode,
        &[
            "--sandbox",
            "read-only",
            "-s=danger-full-access",
            "-a",
            "never",
        ],
    );
    assert_eq!(
        lost(&codex),
        [
            ("--sandbox read-only", LossKind::Restricts),
            ("-s=danger-full-access", LossKind::Widens),
            ("-a never", LossKind::Widens),
        ]
    );
    assert!(LossKind::Restricts.may_loosen() && LossKind::Unknown.may_loosen());
    assert!(!LossKind::Widens.may_loosen());
}

#[test]
fn plan_mode_is_carried_where_it_exists_and_its_loss_counts_as_a_restriction() {
    let source = ["--permission-mode", "plan", "--", "look"];
    let copilot = carried(ProviderKind::Claude, ProviderKind::Copilot, &source);
    assert_eq!(copilot.args, words(&["--plan", "--interactive=look"]));
    let agy = carried(ProviderKind::Copilot, ProviderKind::Agy, &["--mode=plan"]);
    assert_eq!(agy.args, words(&["--mode", "plan"]));

    for to in [ProviderKind::Codex, ProviderKind::Opencode] {
        let translation = carried(ProviderKind::Claude, to, &source);
        assert_eq!(
            lost(&translation),
            [("plan mode", LossKind::Restricts)],
            "{to}"
        );
    }
}

#[test]
fn a_model_crosses_only_under_a_configured_name() {
    let args = words(&["-p", "--model", "opus", "--", "hi"]);

    let without = translate(ProviderKind::Claude, ProviderKind::Codex, &args, &unmapped);
    assert_eq!(without.args, words(&["exec", "--", "hi"]));
    assert_eq!(lost(&without), [("model opus", LossKind::Model)]);

    let mapping = |name: &str| (name == "opus").then(|| "big".to_owned());
    let with = translate(ProviderKind::Claude, ProviderKind::Codex, &args, &mapping);
    assert_eq!(with.args, words(&["exec", "--model", "big", "--", "hi"]));
    assert_eq!(with.losses, Vec::new());

    // The interface of OpenCode has no option for the model.
    let interactive = words(&["--model=opus"]);
    let opencode = translate(
        ProviderKind::Claude,
        ProviderKind::Opencode,
        &interactive,
        &mapping,
    );
    assert_eq!(opencode.args, Vec::<String>::new());
    assert_eq!(lost(&opencode), [("model big", LossKind::Model)]);
}

#[test]
fn an_unknown_option_keeps_the_word_after_it_from_being_the_prompt() {
    let translation = carried(
        ProviderKind::Claude,
        ProviderKind::Codex,
        &["--brand-new", "value", "--other=1", "do it"],
    );

    assert_eq!(translation.args, words(&["--", "do it"]));
    assert_eq!(
        lost(&translation),
        [
            ("--brand-new value", LossKind::Unknown),
            ("--other=1", LossKind::Unknown)
        ]
    );
}

#[test]
fn subcommands_are_reported_whole_and_conversations_stay_behind() {
    for (from, args, kind) in [
        (ProviderKind::Claude, vec!["mcp", "list"], LossKind::Other),
        (
            ProviderKind::Codex,
            vec!["resume", "--last"],
            LossKind::Session,
        ),
        (
            ProviderKind::Codex,
            vec!["exec", "resume", "abc"],
            LossKind::Session,
        ),
        (ProviderKind::Opencode, vec!["serve"], LossKind::Other),
    ] {
        let translation = carried(from, ProviderKind::Copilot, &args);

        let typed = args[usize::from(args[0] == "exec")..].join(" ");
        assert!(
            lost(&translation).contains(&(typed.as_str(), kind)),
            "{from} {args:?}: {translation:?}"
        );
        assert!(!translation.args.iter().any(|arg| arg.contains("list")));
    }
}

#[test]
fn a_bare_word_for_opencode_or_copilot_is_not_taken_for_a_prompt() {
    for from in [
        ProviderKind::Opencode,
        ProviderKind::Copilot,
        ProviderKind::Agy,
    ] {
        let translation = carried(from, ProviderKind::Claude, &["somewhere"]);
        assert_eq!(translation.args, Vec::<String>::new(), "{from}");
        assert_eq!(
            lost(&translation),
            [("somewhere", LossKind::Other)],
            "{from}"
        );
    }
    let run = carried(
        ProviderKind::Opencode,
        ProviderKind::Codex,
        &["run", "fix", "the", "bug"],
    );
    assert_eq!(run.args, words(&["exec", "--", "fix the bug"]));
}

#[test]
fn a_prompt_that_looks_like_an_option_stays_a_prompt() {
    let args = ["--print=--dangerously-skip-permissions"];
    for to in [
        ProviderKind::Claude,
        ProviderKind::Codex,
        ProviderKind::Opencode,
    ] {
        let translation = carried(ProviderKind::Agy, to, &args);
        let tail = &translation.args[translation.args.len() - 2..];
        assert_eq!(
            tail,
            words(&["--", "--dangerously-skip-permissions"]),
            "{to}"
        );
    }
    let copilot = carried(ProviderKind::Agy, ProviderKind::Copilot, &args);
    assert_eq!(
        copilot.args,
        words(&["--prompt=--dangerously-skip-permissions"])
    );
}

#[test]
fn what_cannot_be_asked_for_is_said() {
    let headless = carried(ProviderKind::Claude, ProviderKind::Agy, &["-p"]);
    assert_eq!(
        lost(&headless),
        [("headless mode without a prompt", LossKind::Other)]
    );
    let missing = carried(ProviderKind::Claude, ProviderKind::Codex, &["--model"]);
    assert_eq!(lost(&missing), [("--model", LossKind::Other)]);
}

#[test]
fn each_cli_says_in_its_own_words_that_it_resumes() {
    let resumes = |provider, args: &[&str]| resumes_conversation(provider, &words(args));
    for (provider, args) in [
        (ProviderKind::Claude, vec!["-c"]),
        (ProviderKind::Claude, vec!["--resume=abc"]),
        (ProviderKind::Codex, vec!["resume", "--last"]),
        (ProviderKind::Codex, vec!["-c", "model=x", "fork"]),
        (ProviderKind::Codex, vec!["exec", "resume", "abc"]),
        (ProviderKind::Copilot, vec!["--continue"]),
        (ProviderKind::Agy, vec!["--conversation", "abc"]),
        (ProviderKind::Opencode, vec!["-s", "abc"]),
        (ProviderKind::Opencode, vec!["run", "-c", "more"]),
    ] {
        assert!(resumes(provider, &args), "{provider} {args:?}");
    }
    for (provider, args) in [
        // A setting of Codex, not "continue".
        (ProviderKind::Codex, vec!["-c", "model=x"]),
        (ProviderKind::Codex, vec!["-c=model=x", "hello"]),
        (ProviderKind::Claude, vec!["--session-id", "abc"]),
        // After `--` and as a value these are text.
        (ProviderKind::Claude, vec!["--", "--continue"]),
        (ProviderKind::Agy, vec!["--print", "-c"]),
        (ProviderKind::Copilot, vec!["-p", "resume"]),
        (ProviderKind::Claude, vec![]),
    ] {
        assert!(!resumes(provider, &args), "{provider} {args:?}");
    }
}

#[test]
fn is_headless_detects_headless_invocations_per_dialect() {
    let headless = |provider, args: &[&str]| super::is_headless(provider, &words(args));
    for (provider, args) in [
        (ProviderKind::Codex, vec!["exec", "summarize"]),
        (ProviderKind::Codex, vec!["e", "summarize"]),
        (ProviderKind::Claude, vec!["-p", "summarize"]),
        (ProviderKind::Copilot, vec!["-p", "summarize"]),
        (ProviderKind::Opencode, vec!["run", "summarize"]),
    ] {
        assert!(headless(provider, &args), "{provider} {args:?}");
    }
    for (provider, args) in [
        (ProviderKind::Codex, vec![]),
        (ProviderKind::Codex, vec!["summarize"]),
        (ProviderKind::Claude, vec![]),
        (ProviderKind::Opencode, vec![]),
    ] {
        assert!(!headless(provider, &args), "{provider} {args:?}");
    }
}

#[test]
fn resume_arguments_match_each_provider_dialect() {
    use crate::AdapterRegistry;
    use toly_core::{ResumeMode, SessionId};

    let id: SessionId = "ses_abc123".parse().expect("valid session id");
    for (provider, expected_last, expected_id, expected_picker) in [
        (
            ProviderKind::Agy,
            Some(words(&["--continue"])),
            Some(words(&["--resume", "ses_abc123"])),
            None,
        ),
        (
            ProviderKind::Claude,
            Some(words(&["--continue"])),
            Some(words(&["--resume", "ses_abc123"])),
            Some(words(&["--resume"])),
        ),
        (
            ProviderKind::Codex,
            Some(words(&["resume", "--last"])),
            Some(words(&["resume", "ses_abc123"])),
            Some(words(&["resume"])),
        ),
        (
            ProviderKind::Copilot,
            Some(words(&["--continue"])),
            Some(words(&["--resume", "ses_abc123"])),
            Some(words(&["--resume"])),
        ),
        (
            ProviderKind::Opencode,
            Some(words(&["--continue"])),
            Some(words(&["--session", "ses_abc123"])),
            None,
        ),
    ] {
        assert_eq!(
            super::resume_arguments(provider, &ResumeMode::Last),
            expected_last,
            "{provider} Last"
        );
        assert_eq!(
            super::resume_arguments(provider, &ResumeMode::Id(id.clone())),
            expected_id,
            "{provider} Id"
        );
        assert_eq!(
            super::resume_arguments(provider, &ResumeMode::Picker),
            expected_picker,
            "{provider} Picker"
        );
    }

    let adapter = AdapterRegistry.adapter_for(ProviderKind::Codex);
    let codex_rules = adapter.launch_rules().expect("codex launch rules");
    assert_eq!(
        codex_rules.model_option_index(&words(&["resume", "--last"])),
        1
    );
    assert_eq!(codex_rules.model_option_index(&words(&["--search"])), 0);
}
