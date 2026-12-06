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
                            && ((payload.encoding == "image/png" && valid_png(&payload.bytes, rep))
                                || (payload.encoding == "image/webp"
                                    && valid_webp(&payload.bytes, rep)))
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
    if info.width as u64 * info.height as u64 > 8_000_000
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

/// Validates a stripped, non-animated WebP image (`VP8 `, `VP8L`, or `VP8X`) against
/// the envelope's declared dimensions and byte length. Rejects EXIF/XMP/ICCP/ANIM chunks,
/// spoofed `VP8X` dimensions, duplicate frames, and non-zero RIFF odd-chunk pad bytes.
fn valid_webp(bytes: &[u8], rep: &Value) -> bool {
    if bytes.len() < 20 || bytes.len() > 4 * 1024 * 1024 || rep["encoded_bytes"] != bytes.len() {
        return false;
    }
    if &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return false;
    }
    let riff_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    if riff_size.checked_add(8) != Some(bytes.len()) {
        return false;
    }
    let mut offset = 12usize;
    let mut canvas_dims: Option<(u64, u64)> = None;
    let mut frame_dims: Option<(u64, u64)> = None;
    let mut vp8x_alpha = false;
    let mut saw_alph = false;
    while let Some(hdr) = bytes.get(offset..offset + 8) {
        let fourcc = &hdr[0..4];
        let chunk_len = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
        let padded = chunk_len.checked_add(chunk_len & 1);
        let Some(data_end) = offset.checked_add(8).and_then(|s| s.checked_add(chunk_len)) else {
            return false;
        };
        let Some(next) = offset
            .checked_add(8)
            .and_then(|s| padded.and_then(|p| s.checked_add(p)))
        else {
            return false;
        };
        if next > bytes.len() {
            return false;
        }
        if (chunk_len & 1) == 1 && bytes[data_end] != 0 {
            return false;
        }
        let data = &bytes[offset + 8..data_end];
        match fourcc {
            b"VP8 " => {
                if frame_dims.is_some()
                    || data.len() < 10
                    || (data[0] & 0x01) != 0
                    || data[3..6] != [0x9d, 0x01, 0x2a]
                {
                    return false;
                }
                let w = u64::from(u16::from_le_bytes([data[6], data[7]]) & 0x3fff);
                let h = u64::from(u16::from_le_bytes([data[8], data[9]]) & 0x3fff);
                if w == 0 || h == 0 {
                    return false;
                }
                frame_dims = Some((w, h));
            }
            b"VP8L" => {
                if frame_dims.is_some() || saw_alph || data.len() < 5 || data[0] != 0x2f {
                    return false;
                }
                let bits = u32::from_le_bytes([data[1], data[2], data[3], data[4]]);
                if ((bits >> 29) & 0x07) != 0 {
                    return false;
                }
                let w = u64::from((bits & 0x3fff) + 1);
                let h = u64::from(((bits >> 14) & 0x3fff) + 1);
                frame_dims = Some((w, h));
            }
            b"VP8X" => {
                if offset != 12 || data.len() != 10 {
                    return false;
                }
                let flags = data[0];
                // Only optional ALPH bit (0x10) allowed; reject ICCP, EXIF, XMP, ANIM, reserved.
                if (flags & !0x10) != 0 || data[1..4] != [0, 0, 0] {
                    return false;
                }
                vp8x_alpha = (flags & 0x10) != 0;
                let w = u64::from(u32::from_le_bytes([data[4], data[5], data[6], 0]) + 1);
                let h = u64::from(u32::from_le_bytes([data[7], data[8], data[9], 0]) + 1);
                canvas_dims = Some((w, h));
            }
            b"ALPH" => {
                if !vp8x_alpha || saw_alph || frame_dims.is_some() || data.is_empty() {
                    return false;
                }
                saw_alph = true;
            }
            _ => return false,
        }
        offset = next;
    }
    if offset != bytes.len() {
        return false;
    }
    let Some((width, height)) = frame_dims else {
        return false;
    };
    if let Some(canvas) = canvas_dims
        && canvas != (width, height)
    {
        return false;
    }
    width > 0
        && height > 0
        && width.checked_mul(height).is_some_and(|n| n <= 8_000_000)
        && rep["stored_width"] == width
        && rep["stored_height"] == height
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
