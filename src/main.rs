use fatfish_spikes::{
    Report, fixtures::FixtureRunner, owner_ui::OwnerPanel, storage::StorageProbe,
};
use serde_json::json;

struct Cli;

impl Cli {
    fn run() -> Result<(), String> {
        let args: Vec<_> = std::env::args().skip(1).collect();
        match args
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .as_slice()
        {
            ["fixtures"] => Report::emit(FixtureRunner::run()?),
            ["sqlcipher-inspect", library] => {
                let result = StorageProbe::inspect(library)?;
                let blocked = result["storage_test_eligible"] != true;
                Report::emit(result);
                if blocked {
                    return Err("sqlcipher_build_not_verified".into());
                }
            }
            ["sqlcipher-exercise", library, directory] => {
                Report::emit(StorageProbe::exercise_ephemeral(library, directory)?)
            }
            ["journal-exercise", library, directory] => {
                Report::emit(fatfish_spikes::journal::exercise(
                    std::path::Path::new(library),
                    std::path::Path::new(directory),
                )?)
            }
            ["native-text-exercise", library, directory] => Report::emit(
                fatfish_spikes::runtime::native_text::SyntheticNativeText::exercise(
                    std::path::Path::new(library),
                    std::path::Path::new(directory),
                )?,
            ),
            ["enrolled-app-exercise", library, directory] => Report::emit(
                fatfish_spikes::runtime::enrolled_app::EnrolledApp::exercise(
                    std::path::Path::new(library),
                    std::path::Path::new(directory),
                )?,
            ),
            ["owner-controls-exercise", library, directory] => {
                Report::emit(fatfish_spikes::owner::OwnerControls::exercise(
                    std::path::Path::new(library),
                    std::path::Path::new(directory),
                )?)
            }
            ["owner-ui", "exercise", library, directory] => Report::emit(OwnerPanel::exercise(
                std::path::Path::new(library),
                std::path::Path::new(directory),
            )?),
            ["owner-ui", "exercise", library, directory, html] => {
                Report::emit(OwnerPanel::exercise_to(
                    std::path::Path::new(library),
                    std::path::Path::new(directory),
                    Some(std::path::Path::new(html)),
                )?)
            }
            ["owner-ui", "serve", library, directory] => {
                let mut session = OwnerPanel::open(
                    std::path::Path::new(library),
                    std::path::Path::new(directory),
                )?;
                fatfish_spikes::owner_ui::serve(&mut session, 17463)?;
            }
            ["owner-ui", "serve", library, directory, port] => {
                let port: u16 = port.parse().map_err(|_| "port_invalid")?;
                let mut session = OwnerPanel::open(
                    std::path::Path::new(library),
                    std::path::Path::new(directory),
                )?;
                fatfish_spikes::owner_ui::serve(&mut session, port)?;
            }
            ["live-ax-exercise", library, directory] => {
                Report::emit(fatfish_spikes::runtime::live_ax::LiveAxSlice::exercise(
                    std::path::Path::new(library),
                    std::path::Path::new(directory),
                )?)
            }
            [] | ["help"] | ["--help"] => {
                println!(
                    "fatfish synthetic probes\n  cargo run -- fixtures\n  cargo run -- sqlcipher-inspect /absolute/library\n  cargo run -- sqlcipher-exercise /absolute/library /absolute/new/fixture-directory\n  cargo run -- journal-exercise /absolute/library /absolute/new/fixture-directory\n  cargo run -- native-text-exercise /absolute/library /absolute/new/fixture-directory\n  cargo run -- enrolled-app-exercise /absolute/library /absolute/new/fixture-directory\n  cargo run -- owner-controls-exercise /absolute/library /absolute/new/fixture-directory\n  cargo run -- owner-ui exercise /absolute/library /absolute/new/fixture-directory [html-directory]\n  cargo run -- owner-ui serve /absolute/library /absolute/new/fixture-directory [port]\n  cargo run -- live-ax-exercise /absolute/library /absolute/new/fixture-directory\n  scripts/build-sqlcipher.sh\n  scripts/build-probe.sh [signing identity]\nSee spikes/M1.0/README.md and docs/test-plans/m1.2-storage.md."

                );
            }
            _ => return Err("unknown_command".into()),
        }
        Ok(())
    }
}

fn main() {
    if let Err(reason) = Cli::run() {
        Report::emit(json!({"status":"BLOCKED","reason":reason,"capture_enabled":false}));
        std::process::exit(2);
    }
}
