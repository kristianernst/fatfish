use fatfish_spikes::{
    Report, fixtures::FixtureRunner, owner_ui::OwnerPanel, storage::StorageProbe,
};
use serde_json::json;

struct Cli;

impl Cli {
    fn run() -> Result<(), String> {
        let args: Vec<String> = std::env::args().skip(1).collect();
        match args.as_slice() {
            [cmd] if cmd == "fixtures" => Report::emit(FixtureRunner::run()?),
            [cmd] if cmd == "sqlcipher-linked" => {
                let result = StorageProbe::inspect_linked()?;
                // A failed self-check step names itself; otherwise the generic code.
                let blocked = (result["storage_test_eligible"] != true).then(|| {
                    result["self_check_error"]
                        .as_str()
                        .unwrap_or("sqlcipher_build_not_verified")
                        .to_owned()
                });
                Report::emit(result);
                if let Some(reason) = blocked {
                    return Err(reason);
                }
            }
            [cmd, directory] if cmd == "sqlcipher-exercise" => {
                Report::emit(StorageProbe::exercise_ephemeral(directory)?)
            }
            [cmd, directory] if cmd == "journal-exercise" => Report::emit(
                fatfish_spikes::journal::exercise(std::path::Path::new(directory))?,
            ),
            [cmd, directory] if cmd == "native-text-exercise" => Report::emit(
                fatfish_spikes::runtime::native_text::SyntheticNativeText::exercise(
                    std::path::Path::new(directory),
                )?,
            ),
            [cmd, directory] if cmd == "enrolled-app-exercise" => Report::emit(
                fatfish_spikes::runtime::enrolled_app::EnrolledApp::exercise(
                    std::path::Path::new(directory),
                )?,
            ),
            [cmd, directory] if cmd == "owner-controls-exercise" => Report::emit(
                fatfish_spikes::owner::OwnerControls::exercise(std::path::Path::new(directory))?,
            ),
            [cmd, action, directory] if cmd == "owner-ui" && action == "exercise" => {
                Report::emit(OwnerPanel::exercise(std::path::Path::new(directory))?)
            }
            [cmd, action, directory, html] if cmd == "owner-ui" && action == "exercise" => {
                Report::emit(OwnerPanel::exercise_to(
                    std::path::Path::new(directory),
                    Some(std::path::Path::new(html)),
                )?)
            }
            #[cfg(feature = "owner-ui")]
            [cmd, action, directory] if cmd == "owner-ui" && action == "serve" => {
                let mut session = OwnerPanel::open(std::path::Path::new(directory))?;
                fatfish_spikes::owner_ui::serve(&mut session, 17463)?;
            }
            #[cfg(feature = "owner-ui")]
            [cmd, action, directory, port] if cmd == "owner-ui" && action == "serve" => {
                let port: u16 = port.parse().map_err(|_| "port_invalid")?;
                let mut session = OwnerPanel::open(std::path::Path::new(directory))?;
                fatfish_spikes::owner_ui::serve(&mut session, port)?;
            }
            [cmd, directory] if cmd == "live-ax-exercise" => {
                Report::emit(fatfish_spikes::runtime::live_ax::LiveAxSlice::exercise(
                    std::path::Path::new(directory),
                )?)
            }
            [] => usage(),
            [cmd] if cmd == "help" || cmd == "--help" => usage(),
            _ => return Err("unknown_command".into()),
        }
        Ok(())
    }
}

fn usage() {
    println!(
        "fatfish synthetic probes\n  cargo run -- fixtures\n  cargo run -- sqlcipher-linked\n  cargo run -- sqlcipher-exercise /absolute/new/fixture-directory\n  cargo run -- journal-exercise /absolute/new/fixture-directory\n  cargo run -- native-text-exercise /absolute/new/fixture-directory\n  cargo run -- enrolled-app-exercise /absolute/new/fixture-directory\n  cargo run -- owner-controls-exercise /absolute/new/fixture-directory\n  cargo run -- owner-ui exercise /absolute/new/fixture-directory [html-directory]\n  cargo run --features owner-ui -- owner-ui serve /absolute/new/fixture-directory [port]\n  cargo run -- live-ax-exercise /absolute/new/fixture-directory\n  scripts/build-probe.sh [signing identity]\nSee spikes/M1.0/README.md and docs/test-plans/m1.2-storage.md."
    );
}

fn main() {
    if let Err(reason) = Cli::run() {
        Report::emit(json!({"status":"BLOCKED","reason":reason,"capture_enabled":false}));
        std::process::exit(2);
    }
}

#[cfg(test)]
mod tests {
    /// `[profile.dev] debug = "line-tables-only"` (BRA-213) must still resolve
    /// backtrace frames in this crate to file:line. With `debug = 0` this fails.
    #[test]
    fn backtrace_keeps_file_and_line() {
        let (backtrace, line) = (std::backtrace::Backtrace::force_capture(), line!());
        let rendered = backtrace.to_string();
        let location = format!("{}:{line}:", file!());
        assert!(
            rendered.contains(&location),
            "no {location} frame in backtrace:\n{rendered}"
        );
    }
}
