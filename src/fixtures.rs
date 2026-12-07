use crate::{
    runtime::callins::M13Callins,
    session::{SessionProbe, Signal},
    window::{Geometry, WindowProbe},
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
struct WindowFixture {
    name: String,
    geometry: Geometry,
    expected: Option<(usize, usize)>,
}

pub struct FixtureRunner;

impl FixtureRunner {
    pub fn run() -> Result<Value, String> {
        let signals: Vec<Signal> =
            serde_json::from_str(include_str!("../tests/fixtures/session.json"))
                .map_err(|e| e.to_string())?;
        let mut trace = Vec::new();
        for signal in signals {
            let mut probe = SessionProbe::new();
            if probe.begin().is_some() {
                return Err("default_allow".into());
            }
            probe.enable_synthetic_fixture();
            let ticket = probe.begin().ok_or("fixture_not_enabled")?;
            if !probe.accepts_synthetic_callback(ticket) {
                return Err("fixture_control_failed".into());
            }
            let epoch = probe.signal(signal);
            let late_discarded = !probe.accepts_synthetic_callback(ticket);
            let resume_blocked = probe.begin().is_none();
            probe.enable_synthetic_fixture();
            let old_still_invalid = !probe.accepts_synthetic_callback(ticket);
            if !late_discarded || !resume_blocked || !old_still_invalid {
                return Err("stale_ticket".into());
            }
            trace.push(json!({"signal":signal,"block_epoch":epoch,"late_callback_discarded":late_discarded,
                "automatic_resume_blocked":resume_blocked,"old_ticket_after_explicit_rearm":"rejected",
                "evidence_kind":"synthetic_ordering_only"}));
        }
        let fixtures: Vec<WindowFixture> =
            serde_json::from_str(include_str!("../tests/fixtures/windows.json"))
                .map_err(|e| e.to_string())?;
        let mut windows = Vec::new();
        for fixture in fixtures {
            let actual = WindowProbe::dimensions(fixture.geometry);
            if actual != fixture.expected {
                return Err(format!("geometry:{}", fixture.name));
            }
            windows.push(
                json!({"fixture":fixture.name,"dimensions":actual,"status":"synthetic_pass"}),
            );
        }
        let mut probe = SessionProbe::new();
        probe.enable_synthetic_fixture();
        let a = probe.begin().ok_or("missing_a")?;
        probe.source_changed();
        probe.source_changed();
        if probe.accepts_synthetic_callback(a) {
            return Err("aba_accepted".into());
        }
        Ok(
            json!({"kind":"synthetic_fixture_report","session_trace":trace,"geometry":windows,
            "a_b_a_old_ticket":"rejected","capture_enabled":false,"native_gates":"NOT_ESTABLISHED",
            "m13_callins": M13Callins::fixtures()?}),
        )
    }
}
