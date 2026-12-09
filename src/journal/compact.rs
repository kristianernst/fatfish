//! Format 6 stores each envelope without the fields its own row already holds as columns.
//! A field goes only when its value is exactly what `expand` puts back from those columns,
//! so every read returns the envelope that was written.

use serde_json::{Map, Value};
use zeroize::Zeroizing;

use super::model::SensitiveJson;
use super::schema::zeroize_json;
use super::text;
use crate::storage::{Cell, Connection, Param};

/// What a read selects from `o` for one record: the stored envelope, then `Columns`.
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

fn integer_ref(cell: &Cell) -> Result<i64, String> {
    match cell {
        Cell::Integer(value) => Ok(*value),
        _ => Err("journal_column_type".into()),
    }
}

/// Formats `n` into a decimal string without `std::fmt` machinery.
fn fast_i64_string(n: i64) -> String {
    if n == 0 {
        return "0".to_owned();
    }
    let mut buf = [0u8; 20];
    let neg = n < 0;
    let mut v = n.unsigned_abs();
    let mut i = buf.len();
    while v > 0 {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
    }
    if neg {
        i -= 1;
        buf[i] = b'-';
    }
    std::str::from_utf8(&buf[i..])
        .expect("ascii decimal digits")
        .to_owned()
}

/// Formats `n` into a stack buffer and returns the decimal `&str` slice (zero heap allocation).
fn fast_i64_stack(n: i64, buf: &mut [u8; 20]) -> &str {
    if n == 0 {
        buf[19] = b'0';
        return std::str::from_utf8(&buf[19..]).expect("ascii zero");
    }
    let neg = n < 0;
    let mut v = n.unsigned_abs();
    let mut i = buf.len();
    while v > 0 {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
    }
    if neg {
        i -= 1;
        buf[i] = b'-';
    }
    std::str::from_utf8(&buf[i..]).expect("ascii decimal digits")
}

/// Constructs a Format 6 `time` JSON object with keys inserted in strict sorted order
/// so `BTreeMap` appends directly into a single leaf node without shifts or splits.
fn build_time_owned(
    clock_domain_id: String,
    monotonic_end_ns: String,
    monotonic_start_ns: String,
    wall_end: String,
    wall_start: String,
) -> Value {
    let mut map = Map::new();
    map.insert("clock_domain_id".to_owned(), Value::String(clock_domain_id));
    map.insert(
        "monotonic_end_ns".to_owned(),
        Value::String(monotonic_end_ns),
    );
    map.insert(
        "monotonic_start_ns".to_owned(),
        Value::String(monotonic_start_ns),
    );
    map.insert("wall_end".to_owned(), Value::String(wall_end));
    map.insert("wall_start".to_owned(), Value::String(wall_start));
    Value::Object(map)
}

fn is_time_eq(value: &Value, c: &Columns<'_>, mono_start: &str, mono_end: &str) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    obj.len() == 5
        && obj.get("clock_domain_id").and_then(Value::as_str) == Some(c.clock_domain_id)
        && obj.get("monotonic_end_ns").and_then(Value::as_str) == Some(mono_end)
        && obj.get("monotonic_start_ns").and_then(Value::as_str) == Some(mono_start)
        && obj.get("wall_end").and_then(Value::as_str) == Some(c.wall_end_utc)
        && obj.get("wall_start").and_then(Value::as_str) == Some(c.wall_start_utc)
}

fn remove_if_eq_str(obj: &mut Map<String, Value>, key: &str, expected: &str) {
    if obj.get(key).and_then(Value::as_str) == Some(expected)
        && let Some(mut gone) = obj.remove(key)
    {
        zeroize_json(&mut gone);
    }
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
            device_sequence: integer_ref(device_sequence)?,
            boot_id: text(boot_id)?,
            adapter_submission_id: text(adapter_submission_id)?,
            policy_epoch: integer_ref(policy_epoch)?,
            source_epoch: integer_ref(source_epoch)?,
            session_epoch: integer_ref(session_epoch)?,
            wall_start_utc: text(wall_start_utc)?,
            wall_end_utc: text(wall_end_utc)?,
            monotonic_start_ns: integer_ref(monotonic_start_ns)?,
            monotonic_end_ns: integer_ref(monotonic_end_ns)?,
            clock_domain_id: text(clock_domain_id)?,
        })
    }

    #[cfg(test)]
    fn time_value(&self) -> Value {
        build_time_owned(
            self.clock_domain_id.to_owned(),
            fast_i64_string(self.monotonic_end_ns),
            fast_i64_string(self.monotonic_start_ns),
            self.wall_end_utc.to_owned(),
            self.wall_start_utc.to_owned(),
        )
    }
}

/// Drops each field equal to what the columns rebuild, and a lone representation's `time`
/// when it is the row's. Zero temporary heap allocations on the hot write path.
pub(super) fn compact(envelope: &mut Value, c: &Columns<'_>) {
    let Some(root) = envelope.as_object_mut() else {
        return;
    };
    let mut num_buf = [0u8; 20];
    remove_if_eq_str(root, "observation_id", c.observation_id);
    remove_if_eq_str(root, "workspace_id", c.workspace_id);
    remove_if_eq_str(root, "device_id", c.device_id);
    remove_if_eq_str(
        root,
        "device_sequence",
        fast_i64_stack(c.device_sequence, &mut num_buf),
    );
    remove_if_eq_str(root, "boot_id", c.boot_id);

    if let Some(Value::Object(adapter)) = root.get_mut("adapter") {
        remove_if_eq_str(adapter, "submission_id", c.adapter_submission_id);
    }
    if let Some(Value::Object(source)) = root.get_mut("source") {
        remove_if_eq_str(source, "source_id", c.source_id);
    }
    if let Some(Value::Object(auth)) = root.get_mut("authorization") {
        remove_if_eq_str(auth, "class", "capture");
        remove_if_eq_str(
            auth,
            "policy_epoch",
            fast_i64_stack(c.policy_epoch, &mut num_buf),
        );
        remove_if_eq_str(
            auth,
            "source_epoch",
            fast_i64_stack(c.source_epoch, &mut num_buf),
        );
        remove_if_eq_str(
            auth,
            "session_epoch",
            fast_i64_stack(c.session_epoch, &mut num_buf),
        );
    }

    let mut ms_buf = [0u8; 20];
    let mut me_buf = [0u8; 20];
    let mono_start = fast_i64_stack(c.monotonic_start_ns, &mut ms_buf);
    let mono_end = fast_i64_stack(c.monotonic_end_ns, &mut me_buf);

    if root
        .get("time")
        .is_some_and(|v| is_time_eq(v, c, mono_start, mono_end))
        && let Some(mut gone) = root.remove("time")
    {
        zeroize_json(&mut gone);
    }
    if let Some(only) = lone_representation_in(root)
        && only
            .get("time")
            .is_some_and(|v| is_time_eq(v, c, mono_start, mono_end))
        && let Some(mut gone) = only.remove("time")
    {
        zeroize_json(&mut gone);
    }
}

/// Puts back what `compact` dropped, looking up each nested object at most once
/// and building `time` at most once.
#[cfg(test)]
pub(super) fn expand(envelope: &mut Value, c: &Columns<'_>) {
    let Some(root) = envelope.as_object_mut() else {
        return;
    };
    root.entry("boot_id")
        .or_insert_with(|| Value::String(c.boot_id.to_owned()));
    root.entry("device_id")
        .or_insert_with(|| Value::String(c.device_id.to_owned()));
    root.entry("device_sequence")
        .or_insert_with(|| Value::String(fast_i64_string(c.device_sequence)));
    root.entry("observation_id")
        .or_insert_with(|| Value::String(c.observation_id.to_owned()));
    root.entry("workspace_id")
        .or_insert_with(|| Value::String(c.workspace_id.to_owned()));

    if let Some(Value::Object(adapter)) = root.get_mut("adapter") {
        adapter
            .entry("submission_id")
            .or_insert_with(|| Value::String(c.adapter_submission_id.to_owned()));
    }
    if let Some(Value::Object(source)) = root.get_mut("source") {
        source
            .entry("source_id")
            .or_insert_with(|| Value::String(c.source_id.to_owned()));
    }
    if let Some(Value::Object(auth)) = root.get_mut("authorization") {
        auth.entry("class")
            .or_insert_with(|| Value::String("capture".to_owned()));
        auth.entry("policy_epoch")
            .or_insert_with(|| Value::String(fast_i64_string(c.policy_epoch)));
        auth.entry("session_epoch")
            .or_insert_with(|| Value::String(fast_i64_string(c.session_epoch)));
        auth.entry("source_epoch")
            .or_insert_with(|| Value::String(fast_i64_string(c.source_epoch)));
    }

    let need_root_time = !root.contains_key("time");
    let need_rep_time =
        lone_representation_ref(root).is_some_and(|only| !only.contains_key("time"));
    if need_root_time || need_rep_time {
        let time = c.time_value();
        if need_root_time && need_rep_time {
            if let Some(only) = lone_representation_in(root) {
                only.insert("time".to_owned(), time.clone());
            }
            root.insert("time".to_owned(), time);
        } else if need_root_time {
            root.insert("time".to_owned(), time);
        } else if let Some(only) = lone_representation_in(root) {
            only.insert("time".to_owned(), time);
        }
    }
}

/// Parses a `stored!()` row into a complete envelope with all column-owned fields restored.
#[cfg(test)]
pub(super) fn parse_envelope(row: &[Cell]) -> Result<SensitiveJson, String> {
    if row.len() < 16 {
        return Err("journal_column_type".into());
    }
    let mut envelope = SensitiveJson(
        serde_json::from_str(text(&row[0])?).map_err(|_| "journal_envelope_invalid")?,
    );
    expand(&mut envelope.0, &Columns::from_row(&row[1..16])?);
    Ok(envelope)
}

fn take_text(cell: &mut Cell) -> String {
    match cell {
        Cell::Text(s) => std::mem::take(s),
        _ => unreachable!("cell type validated before take_text"),
    }
}

/// Parses an owned `stored!()` row, moving column strings directly into the reconstructed
/// envelope (zero duplicate string clones, zero intermediate `fields()` array, single pass
/// over `representations`) while preserving 100% of `Record.envelope` fields and `SensitiveJson`
/// zeroization. Returns `(observation_id, has_text_rep, has_image_rep, envelope)`.
pub(super) fn parse_row_owned(
    row: &mut [Cell],
) -> Result<(String, bool, bool, SensitiveJson), String> {
    if row.len() < 16 {
        return Err("journal_column_type".into());
    }
    // Validate every cell type upfront before mutating any cell, so error paths never
    // half-move sensitive strings out of the caller's `Zeroizing` row container.
    let _ = text(&row[0])?;
    let _ = text(&row[1])?;
    let _ = text(&row[2])?;
    let _ = text(&row[3])?;
    let _ = text(&row[4])?;
    let device_sequence = integer_ref(&row[5])?;
    let _ = text(&row[6])?;
    let _ = text(&row[7])?;
    let policy_epoch = integer_ref(&row[8])?;
    let source_epoch = integer_ref(&row[9])?;
    let session_epoch = integer_ref(&row[10])?;
    let _ = text(&row[11])?;
    let _ = text(&row[12])?;
    let monotonic_start_ns = integer_ref(&row[13])?;
    let monotonic_end_ns = integer_ref(&row[14])?;
    let _ = text(&row[15])?;

    let mut envelope = SensitiveJson(
        serde_json::from_str(text(&row[0])?).map_err(|_| "journal_envelope_invalid")?,
    );

    let mut observation_id = Zeroizing::new(take_text(&mut row[1]));
    let mut workspace_id = Zeroizing::new(take_text(&mut row[2]));
    let mut source_id = Zeroizing::new(take_text(&mut row[3]));
    let mut device_id = Zeroizing::new(take_text(&mut row[4]));
    let mut boot_id = Zeroizing::new(take_text(&mut row[6]));
    let mut adapter_submission_id = Zeroizing::new(take_text(&mut row[7]));
    let mut wall_start_utc = Zeroizing::new(take_text(&mut row[11]));
    let mut wall_end_utc = Zeroizing::new(take_text(&mut row[12]));
    let mut clock_domain_id = Zeroizing::new(take_text(&mut row[15]));

    let mut has_text = false;
    let mut has_image = false;

    if let Some(root) = envelope.0.as_object_mut() {
        root.entry("boot_id")
            .or_insert_with(|| Value::String(std::mem::take(&mut *boot_id)));
        root.entry("device_id")
            .or_insert_with(|| Value::String(std::mem::take(&mut *device_id)));
        root.entry("device_sequence")
            .or_insert_with(|| Value::String(fast_i64_string(device_sequence)));
        root.entry("observation_id")
            .or_insert_with(|| Value::String(std::mem::take(&mut *observation_id)));
        root.entry("workspace_id")
            .or_insert_with(|| Value::String(std::mem::take(&mut *workspace_id)));

        if let Some(Value::Object(adapter)) = root.get_mut("adapter") {
            adapter
                .entry("submission_id")
                .or_insert_with(|| Value::String(std::mem::take(&mut *adapter_submission_id)));
        }
        if let Some(Value::Object(source)) = root.get_mut("source") {
            source
                .entry("source_id")
                .or_insert_with(|| Value::String(std::mem::take(&mut *source_id)));
        }
        if let Some(Value::Object(auth)) = root.get_mut("authorization") {
            auth.entry("class")
                .or_insert_with(|| Value::String("capture".to_owned()));
            auth.entry("policy_epoch")
                .or_insert_with(|| Value::String(fast_i64_string(policy_epoch)));
            auth.entry("session_epoch")
                .or_insert_with(|| Value::String(fast_i64_string(session_epoch)));
            auth.entry("source_epoch")
                .or_insert_with(|| Value::String(fast_i64_string(source_epoch)));
        }

        let need_root_time = !root.contains_key("time");
        let mut need_rep_time = false;
        if let Some(Value::Array(reps)) = root.get("representations") {
            for rep in reps {
                if let Some(kind) = rep.get("kind").and_then(Value::as_str) {
                    match kind {
                        "text" => has_text = true,
                        "image" => has_image = true,
                        _ => {}
                    }
                }
            }
            if let [Value::Object(only)] = reps.as_slice() {
                need_rep_time = !only.contains_key("time");
            }
        }

        if need_root_time || need_rep_time {
            let time = build_time_owned(
                std::mem::take(&mut *clock_domain_id),
                fast_i64_string(monotonic_end_ns),
                fast_i64_string(monotonic_start_ns),
                std::mem::take(&mut *wall_end_utc),
                std::mem::take(&mut *wall_start_utc),
            );
            if need_root_time && need_rep_time {
                if let Some(only) = lone_representation_in(root) {
                    only.insert("time".to_owned(), time.clone());
                }
                root.insert("time".to_owned(), time);
            } else if need_root_time {
                root.insert("time".to_owned(), time);
            } else if let Some(only) = lone_representation_in(root) {
                only.insert("time".to_owned(), time);
            }
        }
    }

    let id = envelope
        .0
        .get("observation_id")
        .and_then(Value::as_str)
        .ok_or("journal_envelope_invalid")?
        .to_owned();
    Ok((id, has_text, has_image, envelope))
}

/// Extracts `observation_id` from a `stored!()` row (column 1).
#[cfg(test)]
pub(super) fn row_observation_id(row: &[Cell]) -> Result<String, String> {
    let cell = row.get(1).ok_or_else(|| "journal_column_type".to_owned())?;
    Ok(text(cell)?.to_owned())
}

#[cfg(test)]
fn lone_representation_ref(root: &Map<String, Value>) -> Option<&Map<String, Value>> {
    match root.get("representations")?.as_array()?.as_slice() {
        [only] => only.as_object(),
        _ => None,
    }
}

fn lone_representation_in(root: &mut Map<String, Value>) -> Option<&mut Map<String, Value>> {
    match root
        .get_mut("representations")?
        .as_array_mut()?
        .as_mut_slice()
    {
        [only] => only.as_object_mut(),
        _ => None,
    }
}

/// Inserts one Format 6 `observations` row. `locator` and `feeder` are derived from `envelope`.
pub(super) fn insert(
    db: &Connection,
    into: &str,
    c: &Columns<'_>,
    envelope: &str,
    expires_at_utc: &str,
) -> Result<(), String> {
    let params = [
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
    db.execute(
        &format!(
            "INSERT INTO {into}(observation_id,workspace_id,source_id,device_id,device_sequence,boot_id,adapter_submission_id,policy_epoch,source_epoch,session_epoch,wall_start_utc,wall_end_utc,monotonic_start_ns,monotonic_end_ns,clock_domain_id,envelope_json,locator,feeder,expires_at_utc) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,json_extract(?16,'$.item.locator'),json_extract(?16,'$.source.agent.feeder'),?17)"
        ),
        &params,
    )
}
