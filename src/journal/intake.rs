use super::*;

impl Journal {
    /// Computes the workspace-scoped digest without giving the runtime key material.
    pub fn prepare_payload(
        &self,
        workspace: &WorkspaceId,
        modality: Modality,
        encoding: &str,
        projection_version: &str,
        bytes: Vec<u8>,
    ) -> Payload {
        let mut payload = Payload {
            modality,
            encoding: encoding.into(),
            projection_version: projection_version.into(),
            keyed_digest: [0; 32],
            bytes: Zeroizing::new(bytes),
            dhash: None,
        };
        payload.keyed_digest = self.digest(workspace, &payload);
        payload
    }

    pub(crate) fn validate_submission(
        &self,
        submission: &mut JournalSubmission,
        live: Live<'_>,
    ) -> Result<(), GapReason> {
        let invalid = GapReason::PolicyExcluded;
        if self.paused {
            return Err(GapReason::Paused);
        }
        live(&submission.source, submission.epochs)?;
        schema::validate_submitted(&submission.metadata).map_err(|_| invalid)?;
        let m = &submission.metadata;
        if m["adapter"]["submission_id"] != submission.id.as_str()
            || m["workspace_id"] != submission.workspace.as_str()
            || m["source"]["source_id"] != submission.source.as_str()
            || m["device_id"] != submission.device.as_str()
            || m["boot_id"] != submission.boot.as_str()
            || m["time"]["wall_start"] != submission.wall_start_utc
            || m["time"]["wall_end"] != submission.wall_end_utc
            || !decimal_matches(
                &m["time"]["monotonic_start_ns"],
                submission.monotonic_start_ns,
            )
            || !decimal_matches(&m["time"]["monotonic_end_ns"], submission.monotonic_end_ns)
            || !decimal_matches(
                &m["authorization"]["policy_epoch"],
                submission.epochs.policy.get(),
            )
            || !decimal_matches(
                &m["authorization"]["source_epoch"],
                submission.epochs.source.get(),
            )
            || !decimal_matches(
                &m["authorization"]["session_epoch"],
                submission.epochs.session.get(),
            )
            || m["actor"] != "unknown"
        {
            return Err(invalid);
        }
        if !self
            .check_scope(&submission.workspace, &submission.source, &m["source"])
            .map_err(|_| GapReason::StorageBlocked)?
        {
            return Err(GapReason::SourceChanged);
        }
        if submission.payloads.len() > 2
            || (submission.payloads.len() == 2
                && submission.payloads[0].modality == submission.payloads[1].modality)
        {
            return Err(invalid);
        }
        let reps = m["representations"].as_array().ok_or(invalid)?;
        let intended_text = reps.iter().any(|rep| rep["kind"] == "text");
        if (intended_text && submission.retention != crate::policy::ids::RetentionClass::Text)
            || (!intended_text && submission.retention != crate::policy::ids::RetentionClass::Image)
        {
            return Err(invalid);
        }
        for payload in &submission.payloads {
            if !reps
                .iter()
                .any(|r| r["kind"] == modality_name(payload.modality))
            {
                return Err(invalid);
            }
        }
        let mut kept = Vec::new();
        let mut keep_text = false;
        let mut keep_image = false;
        for payload in std::mem::take(&mut submission.payloads) {
            let name = modality_name(payload.modality);
            let rep = reps.iter().find(|r| r["kind"] == name).ok_or(invalid)?;
            let valid = payload.projection_version == rep["projection_version"]
                && payload.keyed_digest == self.digest(&submission.workspace, &payload)
                && match payload.modality {
                    Modality::Text => {
                        payload.encoding == "approved-text-json"
                            && payload.dhash.is_none()
                            && schema::text_utf8_bytes(&payload.bytes)
                                .is_ok_and(|n| rep["approved_text_utf8_bytes"] == n)
                    }
                    Modality::Image => {
                        payload
                            .dhash
                            .as_ref()
                            .is_none_or(|d| d.len() == 8 || d.len() == 128)
                            && match payload.encoding.as_str() {
                                "image/png" => {
                                    rep["mime_type"] == "image/png"
                                        && valid_png(&payload.bytes, rep)
                                }
                                "image/webp" => {
                                    rep["mime_type"] == "image/webp"
                                        && valid_webp(&payload.bytes, rep)
                                }
                                _ => false,
                            }
                    }
                };
            if valid {
                match payload.modality {
                    Modality::Text => keep_text = true,
                    Modality::Image => keep_image = true,
                }
                kept.push(payload);
            }
        }
        if !keep_text && !keep_image {
            return Err(GapReason::SizeLimit);
        }
        let metadata = &mut submission.metadata;
        let mut reps = metadata["representations"].take();
        let representations = reps.as_array_mut().ok_or(invalid)?;
        let mut survivors = Vec::new();
        for mut rep in representations.drain(..) {
            let kind = rep["kind"].as_str().ok_or(invalid)?;
            let survives = (kind == "text" && keep_text) || (kind == "image" && keep_image);
            if survives {
                survivors.push(rep);
            } else {
                metadata["modality_status"][kind] = json!("failed");
                model::erase_json(&mut rep);
            }
        }
        if survivors.len() == 1 {
            metadata["temporal_relation"] = json!("single_modality");
            metadata["capture_group_id"] = Value::Null;
        }
        metadata["representations"] = Value::Array(survivors);
        submission.payloads = kept;
        Ok(())
    }
}

fn decimal_matches(value: &Value, expected: u64) -> bool {
    value.as_str().and_then(|s| s.parse::<u64>().ok()) == Some(expected)
}

fn valid_webp(bytes: &[u8], rep: &Value) -> bool {
    if bytes.is_empty()
        || bytes.len() > crate::appshot::MAX_WEBP_BYTES
        || rep["encoded_bytes"] != bytes.len()
    {
        return false;
    }
    let Ok(info) = crate::appshot::validate_webp(bytes) else {
        return false;
    };
    rep["stored_width"] == info.width && rep["stored_height"] == info.height
}

fn valid_png(bytes: &[u8], rep: &Value) -> bool {
    if bytes.is_empty() || bytes.len() > 4 * 1024 * 1024 || rep["encoded_bytes"] != bytes.len() {
        return false;
    }
    if !stripped_png(bytes) {
        return false;
    }
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: 32 * 1024 * 1024,
    });
    let Ok(mut reader) = decoder.read_info() else {
        return false;
    };
    let info = reader.info();
    let max_edge = crate::appshot::MAX_STORED_LONG_EDGE;
    if info.width > max_edge
        || info.height > max_edge
        || info.width as u64 * info.height as u64 > 8_000_000
        || rep["stored_width"] != info.width
        || rep["stored_height"] != info.height
        || info.animation_control.is_some()
    {
        return false;
    }
    let Some(size) = reader.output_buffer_size() else {
        return false;
    };
    if size > 32 * 1024 * 1024 {
        return false;
    }
    let mut decoded = Zeroizing::new(vec![0; size]);
    reader.next_frame(&mut decoded).is_ok() && reader.finish().is_ok()
}

fn stripped_png(bytes: &[u8]) -> bool {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return false;
    }
    let mut offset = 8;
    while let Some(header) = bytes.get(offset..offset + 8) {
        let length = u32::from_be_bytes(header[..4].try_into().expect("four bytes")) as usize;
        let Some(end) = offset.checked_add(length).and_then(|n| n.checked_add(12)) else {
            return false;
        };
        if end > bytes.len() {
            return false;
        }
        let kind = &header[4..];
        if !matches!(
            kind,
            b"IHDR" | b"PLTE" | b"tRNS" | b"sRGB" | b"IDAT" | b"IEND"
        ) {
            return false;
        }
        if kind == b"IEND" {
            return length == 0 && end == bytes.len();
        }
        offset = end;
    }
    false
}

#[cfg(test)]
mod webp_tests {
    use super::valid_webp;
    use serde_json::json;

    #[test]
    fn valid_webp_rejects_vp8x_decompression_bomb_empty_iccp_and_nonzero_pad() {
        // P0-1 counterexample 1: VP8X 1x1 + VP8L 16384x16384 + illegal 0xFF pad byte.
        let mut bomb = b"RIFF\x22\x00\x00\x00WEBPVP8X\x0a\x00\x00\x00".to_vec();
        bomb.extend_from_slice(&[0u8; 10]);
        bomb.extend_from_slice(b"VP8L\x05\x00\x00\x00\x2f\xff\xff\xff\x0f\xff");
        assert!(!valid_webp(
            &bomb,
            &json!({"encoded_bytes": bomb.len(), "stored_width": 1, "stored_height": 1})
        ));

        // P0-1 counterexample 2: VP8X with zero image chunks.
        let mut empty = b"RIFF\x16\x00\x00\x00WEBPVP8X\x0a\x00\x00\x00".to_vec();
        empty.extend_from_slice(&[0u8; 10]);
        assert!(!valid_webp(
            &empty,
            &json!({"encoded_bytes": empty.len(), "stored_width": 1, "stored_height": 1})
        ));

        // Clean minimal 2x2 VP8L with legal 0x00 odd pad byte passes.
        let bits: u32 = 1 | (1 << 14);
        let mut payload = vec![0x2f];
        payload.extend_from_slice(&bits.to_le_bytes());
        let mut good = Vec::new();
        let riff_len = (4 + 8 + payload.len() + 1) as u32;
        good.extend_from_slice(b"RIFF");
        good.extend_from_slice(&riff_len.to_le_bytes());
        good.extend_from_slice(b"WEBP");
        good.extend_from_slice(b"VP8L");
        good.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        good.extend_from_slice(&payload);
        good.push(0x00);
        assert!(valid_webp(
            &good,
            &json!({"encoded_bytes": good.len(), "stored_width": 2, "stored_height": 2})
        ));

        // Flipping odd pad byte to 0x01 fails.
        let mut bad_pad = good;
        *bad_pad.last_mut().unwrap() = 0x01;
        assert!(!valid_webp(
            &bad_pad,
            &json!({"encoded_bytes": bad_pad.len(), "stored_width": 2, "stored_height": 2})
        ));

        // VP8X ANIMATION_FLAG (0x02) must be rejected.
        let mut anim_flag = b"RIFF\x24\x00\x00\x00WEBPVP8X\x0a\x00\x00\x00".to_vec();
        anim_flag.extend_from_slice(&[0x02, 0, 0, 0, 1, 0, 0, 1, 0, 0]);
        anim_flag.extend_from_slice(b"VP8L\x05\x00\x00\x00\x2f\x01\x40\x00\x00\x00");
        assert!(!valid_webp(
            &anim_flag,
            &json!({"encoded_bytes": anim_flag.len(), "stored_width": 2, "stored_height": 2})
        ));
    }
}
