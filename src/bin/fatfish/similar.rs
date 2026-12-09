//! `fatfish similar`: find visually similar stored screens over `tiled_dhash`.

use std::io::Write;

use fatfish::engine::{DEFAULT_SIMILAR_DISTANCE, Query, Reader, Reads, SimilarQuery};
use time::OffsetDateTime;

use super::{Cli, Fail, V1, emit, local_offset, rows, say};

pub(super) struct SimilarArgs {
    pub id: String,
    pub query: SimilarQuery,
}

impl Cli {
    /// Parses and validates `fatfish similar` flags before opening the journal.
    pub(super) fn similar_args(&self, query: &Query) -> Result<SimilarArgs, Fail> {
        let ids = self.args.all("--id");
        let [id] = ids.as_slice() else {
            let msg = if ids.is_empty() {
                "similar needs --id. See fatfish similar --help"
            } else {
                "similar takes one --id. See fatfish similar --help"
            };
            return Err(Fail::Usage(msg.into()));
        };
        let max_distance = match self.args.one("--max-distance") {
            None => DEFAULT_SIMILAR_DISTANCE,
            Some(raw) => raw
                .parse::<f64>()
                .ok()
                .filter(|d| d.is_finite() && (0.0..=1.0).contains(d))
                .ok_or_else(|| {
                    Fail::Usage(
                        "--max-distance must be 0.0 to 1.0, for example --max-distance 0.22".into(),
                    )
                })?,
        };
        Ok(SimilarArgs {
            id: (*id).to_owned(),
            query: SimilarQuery {
                limit: query.limit,
                max_distance,
                since: query.since.clone(),
                snippet_bytes: query.snippet_bytes,
            },
        })
    }

    pub(super) fn show_similar(&self, reader: &Reader, req: &SimilarArgs) -> Result<u8, Fail> {
        let hits = reader
            .similar(&req.id, &req.query)
            .map_err(|e| self.since_usage(e))?;
        if hits.is_empty() {
            // Stdout stays empty so a piped agent reads hits only; exit 1 matches `search`.
            let _ = writeln!(
                std::io::stderr(),
                "Nothing visually similar found. Try a larger --max-distance or longer --since"
            );
            return Ok(1);
        }
        if self.json {
            for hit in &hits {
                emit(V1 { v: 1, body: hit })?;
            }
        } else {
            for line in rows::similar_rows(&hits, OffsetDateTime::now_utc(), &local_offset) {
                say(&line)?;
            }
        }
        Ok(0)
    }
}
