//! Format 6 stores each envelope without the fields its own row already holds as columns.
//! A field goes only when its value is exactly what `expand` puts back from those columns,
//! so every read returns the envelope that was written.

use serde_json::{Map, Value, json};
use zeroize::Zeroizing;

use super::model::{SensitiveJson, erase_json};
use super::{TEXT_RETENTION_DAYS, expiry, integer, text};
use crate::storage::{Cell, Connection, Param};

/// What a read selects from `o` for one record: the stored envelope, then `Columns`.
/// Every column here exists in formats 2 through 6.
macro_rules! stored {
    () => {
        "o.envelope_json,o.observation_id,o.workspace_id,o.source_id,o.device_id,o.device_sequence,o.boot_id,o.adapter_submission_id,o.policy_epoch,o.source_epoch,o.session_epoch,o.wall_start_utc,o.wall_end_utc,o.monotonic_start_ns,o.monotonic_end_ns,o.clock_domain_id"
    };
}
pub(super) use stored;

/// The `observations` columns an envelope's stripped fields come back from.
pub(super) struct Columns<'a> {
    pub observation_id: &'a str,
    pub workspace_id: &'a str,
    pub source_id: &'a str,
    pub device_id: &'a str,
    pub device_sequence: i64,
    pub boot_id: &'a str,
    pub adapter_submission_id: &'a str,
    pub policy_epoch: i64,
    pub source_epoch: i64,
    pub session_epoch: i64,
    pub wall_start_utc: &'a str,
    pub wall_end_utc: &'a str,
    pub monotonic_start_ns: i64,
    pub monotonic_end_ns: i64,
    pub clock_domain_id: &'a str,
}

impl<'a> Columns<'a> {
    /// From the 15 cells after the envelope in a `stored!()` row.
    pub(super) fn from_row(row: &'a [Cell]) -> Result<Self, String> {
        let [
            observation_id,
            workspace_id,
            source_id,
            device_id,
            device_sequence,
            boot_id,
            adapter_submission_id,
            policy_epoch,
            source_epoch,
            session_epoch,
            wall_start_utc,
            wall_end_utc,
            monotonic_start_ns,
            monotonic_end_ns,
            clock_domain_id,
        ] = row
        else {
            return Err("journal_column_type".into());
        };
        Ok(Self {
            observation_id: text(observation_id)?,
            workspace_id: text(workspace_id)?,
            source_id: text(source_id)?,
            device_id: text(device_id)?,
            device_sequence: integer(device_sequence.clone())?,
            boot_id: text(boot_id)?,
            adapter_submission_id: text(adapter_submission_id)?,
            policy_epoch: integer(policy_epoch.clone())?,
            source_epoch: integer(source_epoch.clone())?,
            session_epoch: integer(session_epoch.clone())?,
            wall_start_utc: text(wall_start_utc)?,
            wall_end_utc: text(wall_end_utc)?,
            monotonic_start_ns: integer(monotonic_start_ns.clone())?,
            monotonic_end_ns: integer(monotonic_end_ns.clone())?,
            clock_domain_id: text(clock_domain_id)?,
        })
    }

    fn time(&self) -> Value {
        json!({
            "clock_domain_id": self.clock_domain_id,
            "monotonic_end_ns": self.monotonic_end_ns.to_string(),
            "monotonic_start_ns": self.monotonic_start_ns.to_string(),
            "wall_end": self.wall_end_utc,
            "wall_start": self.wall_start_utc,
        })
    }

    /// Every field `compact` may strip, at its path, as the columns rebuild it.
    fn fields(&self) -> [(&'static [&'static str], Value); 12] {
        [
            (&["observation_id"], json!(self.observation_id)),
            (&["workspace_id"], json!(self.workspace_id)),
            (&["device_id"], json!(self.device_id)),
            (
                &["device_sequence"],
                json!(self.device_sequence.to_string()),
            ),
            (&["boot_id"], json!(self.boot_id)),
            (
                &["adapter", "submission_id"],
                json!(self.adapter_submission_id),
            ),
            (&["source", "source_id"], json!(self.source_id)),
            (&["authorization", "class"], json!("capture")),
            (
                &["authorization", "policy_epoch"],
                json!(self.policy_epoch.to_string()),
            ),
            (
                &["authorization", "source_epoch"],
                json!(self.source_epoch.to_string()),
            ),
            (
                &["authorization", "session_epoch"],
                json!(self.session_epoch.to_string()),
            ),
            (&["time"], self.time()),
        ]
    }
}

/// Drops each field equal to what the columns rebuild, and a lone representation's `time`
/// when it is the row's.
pub(super) fn compact(envelope: &mut Value, c: &Columns<'_>) {
    for (path, value) in c.fields() {
        if let Some(object) = parent(envelope, path)
            && object.get(last(path)) == Some(&value)
            && let Some(mut gone) = object.remove(last(path))
        {
            erase_json(&mut gone);
        }
    }
    if let Some(only) = lone_representation(envelope)
        && only.get("time") == Some(&c.time())
        && let Some(mut gone) = only.remove("time")
    {
        erase_json(&mut gone);
    }
}

/// Puts back what `compact` dropped. A stored envelope from formats 2–5 already has
/// every field, so `or_insert` leaves it untouched.
pub(super) fn expand(envelope: &mut Value, c: &Columns<'_>) {
    for (path, value) in c.fields() {
        if let Some(object) = parent(envelope, path) {
            object.entry(last(path)).or_insert(value);
        }
    }
    if let Some(only) = lone_representation(envelope) {
        only.entry("time").or_insert_with(|| c.time());
    }
}

/// Parses a `stored!()` row (format 2–6) or a legacy single-column whole envelope row
/// into a complete envelope with all fields restored.
pub(super) fn parse_envelope(row: &[Cell]) -> Result<SensitiveJson, String> {
    let encoded = row
        .first()
        .ok_or_else(|| "journal_envelope_invalid".to_owned())?;
    let mut envelope = SensitiveJson(
        serde_json::from_str(text(encoded)?).map_err(|_| "journal_envelope_invalid")?,
    );
    if row.len() >= 16 {
        expand(&mut envelope.0, &Columns::from_row(&row[1..16])?);
    }
    Ok(envelope)
}

/// Extracts `observation_id` from either a `stored!()` row (column 1) or a legacy
/// single-column whole envelope row (JSON field), working across formats 2–6.
#[cfg(test)]
pub(super) fn row_observation_id(row: &[Cell]) -> Result<String, String> {
    if row.len() >= 2 {
        return Ok(text(&row[1])?.to_owned());
    }
    let env = parse_envelope(row)?;
    env.0["observation_id"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "journal_envelope_invalid".into())
}

fn parent<'v>(value: &'v mut Value, path: &[&str]) -> Option<&'v mut Map<String, Value>> {
    let mut at = value;
    for name in &path[..path.len() - 1] {
        at = at.get_mut(*name)?;
    }
    at.as_object_mut()
}

fn last(path: &[&'static str]) -> &'static str {
    path[path.len() - 1]
}

fn lone_representation(envelope: &mut Value) -> Option<&mut Map<String, Value>> {
    match envelope
        .get_mut("representations")?
        .as_array_mut()?
        .as_mut_slice()
    {
        [only] => only.as_object_mut(),
        _ => None,
    }
}

/// Format 5 -> 6 copy: every `observations` row, compacted with denormalized `feeder`
/// and `expires_at_utc`, into `observations_v6` in rowid order.
pub(super) fn copy_compacted(db: &Connection) -> Result<(), String> {
    let mut after = 0;
    loop {
        let rows = Zeroizing::new(db.query(
            concat!(
                "SELECT o.rowid,",
                stored!(),
                ",e.expires_at_utc FROM observations o LEFT JOIN observation_expiry e USING(observation_id) WHERE o.rowid>?1 ORDER BY o.rowid LIMIT 500"
            ),
            &[Param::Integer(after)],
        )?);
        let Some(last) = rows.last() else {
            return Ok(());
        };
        after = integer(last[0].clone())?;
        for row in rows.iter() {
            let columns = Columns::from_row(&row[2..17])?;
            let mut envelope = SensitiveJson(
                serde_json::from_str(text(&row[1])?).map_err(|_| "journal_envelope_invalid")?,
            );
            compact(&mut envelope.0, &columns);
            let stored = Zeroizing::new(
                serde_json::to_string(&envelope.0).map_err(|_| "journal_envelope_invalid")?,
            );
            let expires_at = match &row[17] {
                Cell::Text(s) => s.clone(),
                Cell::Null => expiry(columns.wall_end_utc, TEXT_RETENTION_DAYS)?,
                _ => return Err("journal_column_type".into()),
            };
            let rowid = integer(row[0].clone())?;
            insert(
                db,
                "observations_v6",
                Some(rowid),
                &columns,
                &stored,
                &expires_at,
            )?;
        }
    }
}

/// Inserts one format-6 `observations` row (or `observations_v6` during migration),
/// preserving `rowid` when given. `locator` and `feeder` are derived from `envelope`.
pub(super) fn insert(
    db: &Connection,
    into: &str,
    rowid: Option<i64>,
    c: &Columns<'_>,
    envelope: &str,
    expires_at_utc: &str,
) -> Result<(), String> {
    let (column, value) = match rowid {
        Some(_) => ("rowid,", "?18,"),
        None => ("", ""),
    };
    let mut params = vec![
        Param::Text(c.observation_id),
        Param::Text(c.workspace_id),
        Param::Text(c.source_id),
        Param::Text(c.device_id),
        Param::Integer(c.device_sequence),
        Param::Text(c.boot_id),
        Param::Text(c.adapter_submission_id),
        Param::Integer(c.policy_epoch),
        Param::Integer(c.source_epoch),
        Param::Integer(c.session_epoch),
        Param::Text(c.wall_start_utc),
        Param::Text(c.wall_end_utc),
        Param::Integer(c.monotonic_start_ns),
        Param::Integer(c.monotonic_end_ns),
        Param::Text(c.clock_domain_id),
        Param::Text(envelope),
        Param::Text(expires_at_utc),
    ];
    params.extend(rowid.map(Param::Integer));
    db.execute(
        &format!(
            "INSERT INTO {into}({column}observation_id,workspace_id,source_id,device_id,device_sequence,boot_id,adapter_submission_id,policy_epoch,source_epoch,session_epoch,wall_start_utc,wall_end_utc,monotonic_start_ns,monotonic_end_ns,clock_domain_id,envelope_json,locator,feeder,expires_at_utc) VALUES({value}?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,json_extract(?16,'$.item.locator'),json_extract(?16,'$.source.agent.feeder'),?17)"
        ),
        &params,
    )
}
