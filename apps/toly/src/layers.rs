//! The direction dependencies take inside the application. The compiler cannot keep it
//! within one crate, so this test does. Test files may cross it, as one does to check
//! that a command the dashboard shows is one the command line takes.

use std::fs;
use std::path::Path;

/// Where the command line starts, which therefore may use the commands.
const COMMAND_LINE: [&str; 3] = ["cli.rs", "release/notifier.rs", "commands/"];

/// The command that opens the dashboard, the only one that knows the interface.
/// Its files start with this.
const OPENS_THE_DASHBOARD: &str = "commands/dash";

/// Where the interface and the entry point live, which may name the interface.
const INTERFACE: [&str; 3] = ["tui.rs", "tui/", "main.rs"];

fn sources(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
    for entry in fs::read_dir(dir).expect("source directory") {
        let path = entry.expect("source entry").path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
}

#[test]
fn only_the_command_line_uses_commands_and_only_the_dashboard_command_the_interface() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&root, &mut files);
    let within = |name: &str, places: &[&str]| places.iter().any(|place| name.starts_with(place));
    let mut crossed = Vec::new();
    for file in files {
        let name = file
            .strip_prefix(&root)
            .expect("under src")
            .display()
            .to_string();
        if name == "layers.rs" || name.ends_with("tests.rs") {
            continue;
        }
        let text = fs::read_to_string(&file).expect("source");
        if text.contains("crate::commands") && !within(&name, &COMMAND_LINE) {
            crossed.push(format!("{name} uses the commands"));
        }
        let names_interface = text.contains("crate::tui");
        if names_interface && !within(&name, &INTERFACE) && !name.starts_with(OPENS_THE_DASHBOARD) {
            crossed.push(format!("{name} uses the interface"));
        }
    }
    assert!(crossed.is_empty(), "{crossed:#?}");
}
