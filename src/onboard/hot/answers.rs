//! An answer is a human turn with a stable identity. Keeping the words in one
//! place makes edits, redactions and the recorder's taint window agree.
use super::{Cell, Connection, HotStore, HotTurnRow, Param, cell_int, cell_opt_int, cell_text};
use crate::onboard::{contains_sensitive_text, now_wall_ms, validate_session_uuid};
use serde::{Deserialize, Serialize};

pub(super) const CONTEXT_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS hot_turn_context (
    turn_seq INTEGER PRIMARY KEY, answer_id TEXT UNIQUE,
    section TEXT NOT NULL, frame_seq INTEGER, reply_to INTEGER
) STRICT";

pub(super) fn has_context(db: &Connection) -> Result<bool, String> {
    Ok(db.scalar(
        "SELECT count(*) FROM sqlite_schema WHERE type='table' AND name='hot_turn_context'",
        &[],
    )? == Cell::Integer(1))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Answer {
    pub id: String,
    pub section: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame_seq: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Question {
    pub section: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame_seq: Option<i64>,
}

fn label(section: &str) -> Result<&'static str, String> {
    match section {
        "goal" => Ok("Goal"),
        "why" => Ok("Why"),
        "done_when" => Ok("Expected result"),
        "do_not_touch" => Ok("Do not change"),
        "open_questions" => Ok("Open question"),
        "note" => Ok("Walkthrough note"),
        _ => Err("invalid_section".into()),
    }
}

impl Answer {
    pub fn label(&self) -> Result<&'static str, String> {
        label(&self.section)
    }
}

impl Question {
    pub fn label(&self) -> Result<&'static str, String> {
        label(&self.section)
    }
}

impl HotStore {
    /// A live recorder owns the directory lock but accepts interview turns.
    /// Otherwise hold the lock through COMMIT so terminal confirmation cannot
    /// read the previous version while a correction is in flight.
    fn edit_interview<T>(
        &self,
        frame: Option<i64>,
        edit: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let guard = self.try_capture_lock()?;
        self.with_write_txn(|| {
            let meta = self.meta()?;
            if meta.expired_at(now_wall_ms()) {
                return Err("draft_closed".into());
            }
            let state = meta.status.as_str();
            match state {
                "active" | "paused" => {}
                "waiting_for_person" | "stopped" | "ready_for_confirm" if guard.is_some() => {}
                "waiting_for_person" | "stopped" | "ready_for_confirm" | "stopping" => {
                    return Err("capture_busy".into());
                }
                _ => return Err("draft_closed".into()),
            };
            if let Some(frame) = frame
                && (!matches!(state, "stopped" | "ready_for_confirm")
                    || self.frame_by_seq(frame)?.is_none())
            {
                return Err("frame_unavailable".into());
            }
            edit()
        })
    }

    pub fn say(&self, role: &str, text: &str) -> Result<i64, String> {
        if !matches!(role, "agent" | "human") {
            return Err("invalid_answer".into());
        }
        validate_message(text)?;
        self.edit_interview(None, || {
            if role == "human" {
                self.invalidate_proposal()?;
            }
            self.insert_turn(now_wall_ms(), role, text.trim())
        })
    }

    pub fn save_scene_note(&self, scene_id: i64, text: &str) -> Result<i64, String> {
        validate_message(text)?;
        self.edit_interview(None, || {
            self.invalidate_proposal()?;
            self.insert_note(scene_id, now_wall_ms(), text.trim())
        })
    }

    pub fn ask_question(&self, question: &Question, text: &str) -> Result<i64, String> {
        question.label()?;
        validate_message(text)?;
        self.edit_interview(question.frame_seq, || {
            let seq = self.insert_turn(now_wall_ms(), "agent", text.trim())?;
            self.db.execute(
                "INSERT INTO hot_turn_context(turn_seq,section,frame_seq) VALUES(?1,?2,?3)",
                &[
                    Param::Integer(seq),
                    Param::Text(&question.section),
                    question.frame_seq.map_or(Param::Null, Param::Integer),
                ],
            )?;
            Ok(seq)
        })
    }

    /// Replace or remove exactly one app answer, never an agent turn. An edit
    /// advances both cursors so a connected interviewer sees the correction.
    pub fn save_answer(&self, answer: &Answer, text: Option<&str>) -> Result<Option<i64>, String> {
        validate_session_uuid(&answer.id).map_err(|_| "invalid_answer_id")?;
        if let Some(text) = text {
            answer.label()?;
            validate_message(text)?;
        }
        self.edit_interview(answer.frame_seq, || {
            if let Some(reply) = answer.reply_to
                && self.db.scalar("SELECT count(*) FROM hot_turns WHERE seq=?1 AND role='agent'", &[Param::Integer(reply)])? != Cell::Integer(1)
            {
                return Err("question_unavailable".into());
            }
            let key = [Param::Text(&answer.id)];
            let previous = self.db.query(
                "SELECT c.turn_seq,c.section,t.role FROM hot_turn_context c
                 LEFT JOIN hot_turns t ON t.seq=c.turn_seq WHERE c.answer_id=?1", &key,
            )?;
            let mut section = answer.section.clone();
            if let Some(row) = previous.first() {
                if text.is_none() {
                    if row[2] == Cell::Null || cell_text(&row[2])? == "withdrawn" { return Ok(None); }
                    section = cell_text(&row[1])?;
                }
                self.db.execute("DELETE FROM hot_turn_context WHERE answer_id=?1", &key)?;
                self.db.execute("DELETE FROM hot_turns WHERE seq=?1 AND role IN ('human','withdrawn')",
                    &[Param::Integer(cell_int(&row[0])?)])?;
            } else if text.is_none() {
                return Ok(None);
            }

            // An earlier proposal may contain words the person just removed.
            // Invalidate it in the same transaction, including its commit path.
            self.invalidate_proposal()?;
            // Only an incremental poll needs this empty marker. A fresh read
            // sees no trace of the withdrawn answer, even in the turn count.
            let (role, body) = match text {
                Some(t) => ("human", t.trim()),
                None => ("withdrawn", ""),
            };
            let seq = self.insert_turn(now_wall_ms(), role, body)?;
            self.db.execute(
                "INSERT INTO hot_turn_context(turn_seq,answer_id,section,frame_seq,reply_to) VALUES(?1,?2,?3,?4,?5)",
                &[Param::Integer(seq), Param::Text(&answer.id), Param::Text(&section),
                    answer.frame_seq.map_or(Param::Null, Param::Integer),answer.reply_to.map_or(Param::Null, Param::Integer)],
            )?;
            Ok(text.map(|_| seq))
        })
    }

    pub(super) fn invalidate_proposal(&self) -> Result<(), String> {
        self.db.execute(
            "UPDATE meta SET draft_brief_md='', status=CASE WHEN status='ready_for_confirm'
             THEN 'stopped' ELSE status END WHERE singleton=1 AND
             (draft_brief_md<>'' OR status='ready_for_confirm')",
            &[],
        )
    }

    pub(super) fn turn_page(
        &self,
        after: i64,
        by_poll: bool,
    ) -> Result<(Vec<HotTurnRow>, i64), String> {
        let cursor = if by_poll { "t.poll_seq" } else { "t.seq" };
        // Never cite a frame or question which has since been removed.
        let fields = if has_context(&self.db)? {
            "a.answer_id,a.section,f.seq,q.seq FROM hot_turns t
             LEFT JOIN hot_turn_context a ON a.turn_seq=t.seq
             LEFT JOIN hot_frames f ON f.seq=a.frame_seq AND f.tainted=0
             LEFT JOIN hot_turns q ON q.seq=a.reply_to AND q.role='agent'"
        } else {
            "NULL,NULL,NULL,NULL FROM hot_turns t"
        };
        let fresh = if after <= 0 {
            "AND t.role<>'withdrawn'"
        } else {
            ""
        };
        let sql = format!(
            "SELECT {cursor},t.seq,t.ts_ms,t.role,t.text,{fields}
                           WHERE {cursor}>?1 {fresh} ORDER BY {cursor} ASC LIMIT 500"
        );
        let (mut turns, cursor) = self.page_by_key(
            after,
            |c| self.db.query(&sql, &[Param::Integer(c)]),
            |row| {
                let answer = match &row[5] {
                    Cell::Null => None,
                    _ => Some(Answer {
                        id: cell_text(&row[5])?,
                        section: cell_text(&row[6])?,
                        frame_seq: cell_opt_int(&row[7])?,
                        reply_to: cell_opt_int(&row[8])?,
                    }),
                };
                let role = cell_text(&row[3])?;
                let question = if role == "agent" && row[6] != Cell::Null {
                    Some(Question {
                        section: cell_text(&row[6])?,
                        frame_seq: cell_opt_int(&row[7])?,
                    })
                } else {
                    None
                };
                Ok((
                    cell_int(&row[0])?,
                    HotTurnRow {
                        seq: cell_int(&row[1])?,
                        ts_ms: cell_int(&row[2])?,
                        role,
                        text: cell_text(&row[4])?,
                        answer,
                        question,
                    },
                ))
            },
        )?;
        // Also screen old drafts at read time. Keep the raw cursor so that a
        // filtered turn cannot stall a connected interviewer's next poll.
        turns.retain(|t| !contains_sensitive_text(&t.text) && !contains_sensitive_text(&t.role));
        Ok((turns, cursor))
    }
}

fn validate_message(text: &str) -> Result<(), String> {
    if text.trim().is_empty()
        || text.len() > crate::onboard::compact::MAX_BRIEF_BYTES
        || text.contains('\0')
    {
        return Err("invalid_answer".into());
    }
    if contains_sensitive_text(text) {
        return Err("secret_detected".into());
    }
    Ok(())
}
