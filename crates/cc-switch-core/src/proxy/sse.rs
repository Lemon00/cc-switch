#[inline]
/// 取 main 的实现（无两次 format! 分配）。调用方都在本 crate 内，`pub(crate)`
/// 足够；core 的 `pub mod sse` 保持不变。
pub(crate) fn strip_sse_field<'a>(line: &'a str, field: &str) -> Option<&'a str> {
    let value = line.strip_prefix(field)?.strip_prefix(':')?;
    Some(value.strip_prefix(' ').unwrap_or(value))
}

/// Split an SSE event block into lines per WHATWG SSE line endings (`\r\n`, `\n`, or bare `\r`).
pub(crate) fn split_sse_lines(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                lines.push(&text[start..i]);
                i += 1;
                start = i;
            }
            b'\r' => {
                lines.push(&text[start..i]);
                i += 1;
                if i < bytes.len() && bytes[i] == b'\n' {
                    i += 1;
                }
                start = i;
            }
            _ => i += 1,
        }
    }
    lines.push(&text[start..]);
    lines
}

/// Locate the first complete SSE event whose delimiter starts at or after
/// `from` (a char boundary). Returns `(block_end, next_block_start)`.
#[inline]
fn find_sse_block_from(buffer: &str, from: usize) -> Option<(usize, usize)> {
    let bytes = buffer.as_bytes();
    let mut offset = from;
    while let Some(pos) = buffer[offset..].find(['\n', '\r']) {
        let start = offset + pos;
        let (first_end, first_was_bare_cr) = if bytes[start] == b'\n' {
            (start + 1, false)
        } else {
            // Bare CR vs CRLF: wait for one more byte if at buffer end.
            let &next_byte = bytes.get(start + 1)?;
            if next_byte == b'\n' {
                (start + 2, false)
            } else {
                (start + 1, true)
            }
        };

        let &second = bytes.get(first_end)?;
        if second == b'\n' {
            return Some((start, first_end + 1));
        }
        if second == b'\r' {
            if bytes.get(first_end + 1) == Some(&b'\n') {
                return Some((start, first_end + 2));
            }
            if first_was_bare_cr {
                // Bare-CR SSE (`\r\r`): emit immediately without stalling on EOF.
                return Some((start, first_end + 1));
            }
            if first_end + 1 == bytes.len() {
                // Could be the start of `\n\r\n` or `\r\n\r\n`; wait for next byte.
                return None;
            }
            return Some((start, first_end + 1));
        }

        offset = first_end;
    }
    None
}

/// Earliest position a later scan has to revisit: up to three trailing bytes
/// (`\r\n\r`) may still turn into a delimiter once more data arrives.
#[inline]
fn sse_resume_point(pending: &str) -> usize {
    let mut at = pending.len().saturating_sub(3);
    while !pending.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// SSE events of a body that is already complete, borrowed in place.
///
/// [`Self::remainder`] is the trailing text after the last delimiter, which
/// callers treat as a final event when the upstream omitted the blank line.
pub(crate) struct SseBlocks<'a> {
    text: &'a str,
    pos: usize,
}

impl<'a> SseBlocks<'a> {
    pub(crate) fn new(text: &'a str) -> Self {
        Self { text, pos: 0 }
    }

    pub(crate) fn remainder(&self) -> &'a str {
        &self.text[self.pos..]
    }
}

impl<'a> Iterator for SseBlocks<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        let rest = &self.text[self.pos..];
        let (end, next) = find_sse_block_from(rest, 0)?;
        self.pos += next;
        Some(&rest[..end])
    }
}

/// 单个未完成 SSE 事件（及 pending 总缓冲）的字节上限，防止恶意/异常上游无分隔符灌爆内存。
pub(crate) const MAX_SSE_PENDING_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SkipDelimiterState {
    Normal,
    AfterCr,
    AfterLf,
    AfterLfCr,
}

impl SkipDelimiterState {
    fn from_pending(text: &str, utf8_remainder: &[u8]) -> Self {
        if !utf8_remainder.is_empty() {
            return Self::Normal;
        }
        let bytes = text.as_bytes();
        if bytes.ends_with(b"\n") {
            Self::AfterLf
        } else if bytes.ends_with(b"\n\r") {
            Self::AfterLfCr
        } else if bytes.ends_with(b"\r") {
            Self::AfterCr
        } else {
            Self::Normal
        }
    }

    fn advance_until_delimiter(&mut self, bytes: &[u8]) -> Option<usize> {
        for (idx, &byte) in bytes.iter().enumerate() {
            match (*self, byte) {
                (Self::AfterLf | Self::AfterLfCr, b'\n') => return Some(idx + 1),
                (Self::AfterCr, b'\r') => return Some(idx + 1),
                (Self::AfterCr, b'\n') => *self = Self::AfterLf,
                (Self::AfterLf, b'\r') => *self = Self::AfterLfCr,
                (Self::AfterLfCr, _) => return Some(idx),
                (_, b'\n') => *self = Self::AfterLf,
                (_, b'\r') => *self = Self::AfterCr,
                _ => *self = Self::Normal,
            }
        }
        None
    }
}

/// Incremental SSE framer for a streamed body.
///
/// Events are handed out as slices of the internal buffer; consumed text is
/// dropped once per incoming chunk instead of once per event, and a scan that
/// found no delimiter resumes near the end instead of rescanning a long
/// partial event.
#[derive(Debug, Default)]
pub(crate) struct SseBuffer {
    text: String,
    utf8_remainder: Vec<u8>,
    /// Start of the text not yet returned by [`Self::next_block`].
    consumed: usize,
    /// Where the next delimiter scan starts; always `>= consumed`.
    scan_from: usize,
    /// Start of the current unterminated event in `self.text` (tracked when
    /// `max_pending_bytes` is set); always `>= consumed` and `<= text.len()`.
    current_event_start: usize,
    max_pending_bytes: Option<usize>,
    skip_delimiter_state: Option<SkipDelimiterState>,
    dropped_oversized_events: usize,
}

impl SseBuffer {
    pub(crate) fn new() -> Self {
        Self::with_max_pending_bytes(MAX_SSE_PENDING_BYTES)
    }

    pub(crate) fn with_max_pending_bytes(max_pending_bytes: usize) -> Self {
        Self {
            max_pending_bytes: Some(max_pending_bytes),
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn dropped_oversized_events(&self) -> usize {
        self.dropped_oversized_events
    }

    /// Append raw bytes; multi-byte characters split across chunks are held
    /// back until complete (see [`append_utf8_safe`]).
    pub(crate) fn inspect_bytes(&mut self, mut bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.compact();
        let Some(max_pending_bytes) = self.max_pending_bytes else {
            append_utf8_safe(&mut self.text, &mut self.utf8_remainder, bytes);
            return;
        };

        while !bytes.is_empty() {
            if let Some(mut state) = self.skip_delimiter_state {
                match state.advance_until_delimiter(bytes) {
                    Some(next_offset) => {
                        self.skip_delimiter_state = None;
                        bytes = &bytes[next_offset..];
                        continue;
                    }
                    None => {
                        self.skip_delimiter_state = Some(state);
                        return;
                    }
                }
            }

            let mut state = SkipDelimiterState::from_pending(
                &self.text[self.current_event_start..],
                &self.utf8_remainder,
            );
            match state.advance_until_delimiter(bytes) {
                Some(next_offset) => {
                    if self.event_would_overflow(next_offset, max_pending_bytes) {
                        self.discard_current_event();
                    } else {
                        append_utf8_safe(
                            &mut self.text,
                            &mut self.utf8_remainder,
                            &bytes[..next_offset],
                        );
                        self.current_event_start = self.text.len();
                    }
                    bytes = &bytes[next_offset..];
                }
                None => {
                    if self.event_would_overflow(bytes.len(), max_pending_bytes) {
                        self.discard_current_event();
                        self.skip_delimiter_state = Some(state);
                    } else {
                        append_utf8_safe(&mut self.text, &mut self.utf8_remainder, bytes);
                    }
                    return;
                }
            }
        }
    }

    /// Conversion must fail on overflow instead of silently losing tool arguments.
    pub(crate) fn push_bytes(&mut self, bytes: &[u8]) -> Result<(), std::io::Error> {
        let dropped = self.dropped_oversized_events;
        self.inspect_bytes(bytes);
        if self.dropped_oversized_events != dropped {
            Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "SSE event exceeded size limit",
            ))
        } else {
            Ok(())
        }
    }
    pub(crate) fn push_str(&mut self, text: &str) -> Result<(), std::io::Error> {
        self.push_bytes(text.as_bytes())
    }

    /// Next complete event (without its delimiter), or `None` until more data
    /// arrives.
    pub(crate) fn next_block(&mut self) -> Option<&str> {
        let pending = &self.text[self.consumed..];
        match find_sse_block_from(pending, self.scan_from - self.consumed) {
            Some((end, next)) => {
                let start = self.consumed;
                self.consumed += next;
                self.scan_from = self.consumed;
                Some(&self.text[start..start + end])
            }
            None => {
                self.scan_from = self.consumed + sse_resume_point(pending);
                None
            }
        }
    }

    /// Text received but not yet returned as an event.
    pub(crate) fn pending(&self) -> &str {
        &self.text[self.consumed..]
    }

    /// Discard the pending text (an incomplete UTF-8 tail is kept).
    pub(crate) fn clear(&mut self) {
        self.text.clear();
        self.consumed = 0;
        self.scan_from = 0;
        self.current_event_start = 0;
    }

    /// End of stream: the pending text plus any incomplete UTF-8 tail,
    /// decoded lossily.
    pub(crate) fn take_tail(&mut self) -> String {
        self.compact();
        if !self.utf8_remainder.is_empty() {
            let remainder = std::mem::take(&mut self.utf8_remainder);
            self.text.push_str(&String::from_utf8_lossy(&remainder));
        }
        self.scan_from = 0;
        self.current_event_start = 0;
        std::mem::take(&mut self.text)
    }

    /// Mid-stream handoff: drain all pending UTF-8 text plus any raw incomplete
    /// UTF-8 tail bytes without lossy decoding.
    pub(crate) fn take_pending_bytes(&mut self) -> Vec<u8> {
        self.compact();
        let mut out = std::mem::take(&mut self.text).into_bytes();
        if !self.utf8_remainder.is_empty() {
            out.extend_from_slice(&self.utf8_remainder);
            self.utf8_remainder.clear();
        }
        self.scan_from = 0;
        self.current_event_start = 0;
        self.skip_delimiter_state = None;
        out
    }

    /// JSON fallbacks cannot use per-event accounting: blank lines are legal JSON whitespace.
    pub(crate) fn check_pending_document_size(&self) -> Result<(), std::io::Error> {
        if self.max_pending_bytes.is_some_and(|max| {
            self.pending()
                .len()
                .saturating_add(self.utf8_remainder.len())
                > max
        }) {
            Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Response document exceeded size limit",
            ))
        } else {
            Ok(())
        }
    }

    fn event_would_overflow(&self, incoming_len: usize, max_pending_bytes: usize) -> bool {
        self.text
            .len()
            .saturating_sub(self.current_event_start)
            .saturating_add(self.utf8_remainder.len())
            .saturating_add(incoming_len)
            > max_pending_bytes
    }

    fn discard_current_event(&mut self) {
        self.dropped_oversized_events += 1;
        self.text.truncate(self.current_event_start);
        self.text.shrink_to_fit();
        self.utf8_remainder.clear();
        self.scan_from = self.scan_from.min(self.current_event_start);
    }

    fn compact(&mut self) {
        if self.consumed > 0 {
            self.text.drain(..self.consumed);
            self.scan_from -= self.consumed;
            self.current_event_start = self.current_event_start.saturating_sub(self.consumed);
            self.consumed = 0;
        }
    }
}

/// Append raw bytes to a UTF-8 `String` buffer, correctly handling multi-byte
/// characters that are split across chunk boundaries.
///
/// `remainder` accumulates trailing bytes from the previous chunk that form an
/// incomplete UTF-8 sequence (at most 3 bytes under normal operation). On each
/// call the remainder is prepended to `new_bytes`, the longest valid UTF-8
/// prefix is appended to `buffer`, and any trailing incomplete bytes are saved
/// back into `remainder` for the next call.
///
/// A defensive guard discards `remainder` via lossy conversion if it ever
/// exceeds 3 bytes, which cannot happen with well-formed UTF-8 streams.
pub fn append_utf8_safe(buffer: &mut String, remainder: &mut Vec<u8>, new_bytes: &[u8]) {
    // Build the byte slice to decode: prepend any leftover bytes from previous chunk.
    let (owned, bytes): (Option<Vec<u8>>, &[u8]) = if remainder.is_empty() {
        (None, new_bytes)
    } else {
        // Defensive guard: remainder should never exceed 3 bytes (max incomplete
        // UTF-8 sequence is 3 bytes: a 4-byte char missing its last byte). If it
        // does, the stream is producing genuinely invalid bytes; flush them lossy
        // and start fresh.
        if remainder.len() > 3 {
            buffer.push_str(&String::from_utf8_lossy(remainder));
            remainder.clear();
            (None, new_bytes)
        } else {
            let mut combined = std::mem::take(remainder);
            combined.extend_from_slice(new_bytes);
            (Some(combined), &[])
        }
    };
    let input = owned.as_deref().unwrap_or(bytes);

    // Decode loop: consume all valid UTF-8 and any genuinely invalid bytes,
    // only leaving a trailing incomplete sequence in remainder.
    let mut pos = 0;
    loop {
        match std::str::from_utf8(&input[pos..]) {
            Ok(s) => {
                buffer.push_str(s);
                // Everything consumed – remainder stays empty.
                return;
            }
            Err(e) => {
                let valid_up_to = pos + e.valid_up_to();
                let valid_slice = &input[pos..valid_up_to];
                match std::str::from_utf8(valid_slice) {
                    Ok(valid) => buffer.push_str(valid),
                    Err(_) => buffer.push_str(&String::from_utf8_lossy(valid_slice)),
                }
                if let Some(invalid_len) = e.error_len() {
                    // Genuinely invalid byte(s) – emit U+FFFD and continue.
                    buffer.push('\u{FFFD}');
                    pos = valid_up_to + invalid_len;
                } else {
                    // Incomplete trailing sequence – stash for next chunk.
                    *remainder = input[valid_up_to..].to_vec();
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn json_document_limit_counts_blank_line_separated_fragments() {
        let mut sse = super::SseBuffer::with_max_pending_bytes(32);
        sse.push_bytes(b"{\n\n\"a\": 1234567890,\n\n")
            .unwrap();
        sse.push_bytes(b"\"b\": 1234567890\n\n}").unwrap();
        assert!(sse.check_pending_document_size().is_err());
    }

    use super::{append_utf8_safe, strip_sse_field, SseBlocks, SseBuffer};

    #[test]
    fn strip_sse_field_accepts_optional_space() {
        assert_eq!(
            strip_sse_field("data: {\"ok\":true}", "data"),
            Some("{\"ok\":true}")
        );
        assert_eq!(
            strip_sse_field("data:{\"ok\":true}", "data"),
            Some("{\"ok\":true}")
        );
        assert_eq!(
            strip_sse_field("event: message_start", "event"),
            Some("message_start")
        );
        assert_eq!(
            strip_sse_field("event:message_start", "event"),
            Some("message_start")
        );
        assert_eq!(strip_sse_field("id:1", "data"), None);
    }

    fn drain_blocks(sse: &mut SseBuffer) -> Vec<String> {
        let mut blocks = Vec::new();
        while let Some(block) = sse.next_block() {
            blocks.push(block.to_string());
        }
        blocks
    }

    #[test]
    fn sse_buffer_supports_lf_and_crlf_delimiters() {
        for input in [
            "data: {\"ok\":true}\n\nrest",
            "data: {\"ok\":true}\r\n\r\nrest",
        ] {
            let mut sse = SseBuffer::new();
            sse.push_str(input).unwrap();

            assert_eq!(drain_blocks(&mut sse), ["data: {\"ok\":true}"]);
            assert_eq!(sse.pending(), "rest");
        }
    }

    #[test]
    fn sse_buffer_emits_bare_cr_event_immediately_without_waiting_for_eof() {
        let mut sse = SseBuffer::with_max_pending_bytes(64 * 1024);
        let event = "event: message_start\rdata: {\"type\":\"message_start\",\"message\":{\"model\":\"upstream\"}}\r\r";
        sse.push_bytes(event.as_bytes()).unwrap();
        assert_eq!(
            sse.next_block(),
            Some("event: message_start\rdata: {\"type\":\"message_start\",\"message\":{\"model\":\"upstream\"}}")
        );
        assert!(sse.next_block().is_none());
        assert!(sse.pending().is_empty());

        // Split between the two CR bytes of `\r\r`
        let mut split_sse = SseBuffer::new();
        split_sse.push_bytes(b"data: first\r").unwrap();
        assert!(split_sse.next_block().is_none());
        split_sse.push_bytes(b"\rdata: second\r\r").unwrap();
        assert_eq!(
            drain_blocks(&mut split_sse),
            ["data: first", "data: second"]
        );
    }

    #[test]
    fn sse_buffer_take_pending_bytes_preserves_raw_utf8_remainder() {
        let mut sse = SseBuffer::new();
        let full = "data: first\n\ndata: {\"text\":\"中文\"}\n\n";
        let zhong_start = full.find('中').unwrap();
        // Cut right after the first byte of '中' (3-byte UTF-8 sequence)
        let split_at = zhong_start + 1;

        sse.push_bytes(&full.as_bytes()[..split_at]).unwrap();
        assert_eq!(sse.next_block(), Some("data: first"));

        let pending = sse.take_pending_bytes();
        assert!(sse.pending().is_empty());
        assert!(sse.take_pending_bytes().is_empty());

        let mut reconstructed = pending;
        reconstructed.extend_from_slice(&full.as_bytes()[split_at..]);
        assert_eq!(
            String::from_utf8(reconstructed).expect("valid utf8 after reassembly"),
            "data: {\"text\":\"中文\"}\n\n"
        );
    }

    #[test]
    fn sse_framing_handles_mixed_line_endings_across_chunks() {
        for delimiter in ["\n\n", "\r\n\r\n", "\n\r\n", "\r\n\n"] {
            let first = "event: message\r\ndata: first";
            let input = format!("{first}{delimiter}data: second\n\npartial");

            // Exercise every possible transport split, including inside CRLF.
            for split in 0..=input.len() {
                let mut sse = SseBuffer::new();
                let mut blocks = Vec::new();
                for chunk in [&input[..split], &input[split..]] {
                    sse.push_bytes(chunk.as_bytes()).unwrap();
                    blocks.extend(drain_blocks(&mut sse));
                }
                assert_eq!(
                    blocks,
                    [first, "data: second"],
                    "{delimiter:?}, split {split}"
                );
                assert_eq!(sse.pending(), "partial");
            }

            // A complete mixed delimiter must dispatch without another event.
            let mut sse = SseBuffer::new();
            sse.push_str(&format!("{first}{delimiter}")).unwrap();
            assert_eq!(drain_blocks(&mut sse), [first]);
            assert!(sse.pending().is_empty());

            let mut blocks = SseBlocks::new(&input);
            assert_eq!(blocks.by_ref().collect::<Vec<_>>(), [first, "data: second"]);
            assert_eq!(blocks.remainder(), "partial");
        }
    }

    #[test]
    fn sse_buffer_matches_whole_body_framing_when_fed_byte_by_byte() {
        // A long event, CRLF and mixed delimiters, an empty event and multi-byte
        // text: feeding one byte at a time exercises every scan resume point.
        let long = format!("data: {}", "中文\\n".repeat(200));
        let input = format!("{long}\r\n\r\nevent: a\r\ndata: 1\n\r\n\n\ndata: 😀\r\n\ndata: tail");
        let mut whole = SseBlocks::new(&input);
        let expected = whole.by_ref().map(str::to_string).collect::<Vec<_>>();
        assert_eq!(
            expected,
            [long.as_str(), "event: a\r\ndata: 1", "", "data: 😀"]
        );
        assert_eq!(whole.remainder(), "data: tail");

        let mut sse = SseBuffer::new();
        let mut blocks = Vec::new();
        for byte in input.as_bytes() {
            sse.push_bytes(std::slice::from_ref(byte)).unwrap();
            blocks.extend(drain_blocks(&mut sse));
        }
        assert_eq!(blocks, expected);
        assert_eq!(sse.pending(), "data: tail");
    }

    #[test]
    fn sse_buffer_tail_and_clear() {
        let mut sse = SseBuffer::new();
        sse.push_bytes(b"data: a\n\ndata: b").unwrap();
        assert_eq!(drain_blocks(&mut sse), ["data: a"]);
        // An incomplete multi-byte tail is held back until the stream ends.
        sse.push_bytes(&"中".as_bytes()[..2]).unwrap();
        assert_eq!(sse.pending(), "data: b");
        assert_eq!(sse.take_tail(), "data: b\u{FFFD}");
        assert!(sse.pending().is_empty());

        // `clear` drops pending text but keeps the incomplete character.
        sse.push_bytes(b"{\"partial\"").unwrap();
        sse.push_bytes(&"中".as_bytes()[..1]).unwrap();
        sse.clear();
        assert!(sse.pending().is_empty());
        sse.push_bytes(&"中".as_bytes()[1..]).unwrap();
        sse.push_str("\n\n").unwrap();
        assert_eq!(drain_blocks(&mut sse), ["中"]);
    }

    // ------------------------------------------------------------------
    // append_utf8_safe tests
    // ------------------------------------------------------------------

    #[test]
    fn ascii_passthrough() {
        let mut buf = String::new();
        let mut rem = Vec::new();
        append_utf8_safe(&mut buf, &mut rem, b"hello world");
        assert_eq!(buf, "hello world");
        assert!(rem.is_empty());
    }

    #[test]
    fn complete_multibyte_in_single_chunk() {
        let mut buf = String::new();
        let mut rem = Vec::new();
        append_utf8_safe(&mut buf, &mut rem, "你好世界".as_bytes());
        assert_eq!(buf, "你好世界");
        assert!(rem.is_empty());
    }

    #[test]
    fn split_multibyte_across_two_chunks() {
        // "你" = E4 BD A0 (3 bytes)
        let bytes = "你".as_bytes();
        assert_eq!(bytes.len(), 3);

        let mut buf = String::new();
        let mut rem = Vec::new();

        // Chunk 1: first 2 bytes (incomplete)
        append_utf8_safe(&mut buf, &mut rem, &bytes[..2]);
        assert_eq!(buf, "");
        assert_eq!(rem.len(), 2);

        // Chunk 2: last byte completes the character
        append_utf8_safe(&mut buf, &mut rem, &bytes[2..]);
        assert_eq!(buf, "你");
        assert!(rem.is_empty());
    }

    #[test]
    fn split_four_byte_char_across_chunks() {
        // 😀 = F0 9F 98 80 (4 bytes)
        let bytes = "😀".as_bytes();
        assert_eq!(bytes.len(), 4);

        let mut buf = String::new();
        let mut rem = Vec::new();

        // Send 1 byte at a time
        append_utf8_safe(&mut buf, &mut rem, &bytes[..1]);
        assert_eq!(buf, "");
        assert_eq!(rem.len(), 1);

        append_utf8_safe(&mut buf, &mut rem, &bytes[1..2]);
        assert_eq!(buf, "");
        assert_eq!(rem.len(), 2);

        append_utf8_safe(&mut buf, &mut rem, &bytes[2..3]);
        assert_eq!(buf, "");
        assert_eq!(rem.len(), 3);

        append_utf8_safe(&mut buf, &mut rem, &bytes[3..]);
        assert_eq!(buf, "😀");
        assert!(rem.is_empty());
    }

    #[test]
    fn mixed_ascii_and_split_multibyte() {
        // "hi你" = 68 69 E4 BD A0
        let all = "hi你".as_bytes();
        assert_eq!(all.len(), 5);

        let mut buf = String::new();
        let mut rem = Vec::new();

        // Chunk 1: "hi" + first byte of "你"
        append_utf8_safe(&mut buf, &mut rem, &all[..3]);
        assert_eq!(buf, "hi");
        assert_eq!(rem.len(), 1);

        // Chunk 2: remaining 2 bytes of "你"
        append_utf8_safe(&mut buf, &mut rem, &all[3..]);
        assert_eq!(buf, "hi你");
        assert!(rem.is_empty());
    }

    #[test]
    fn multiple_split_characters_in_sequence() {
        let text = "你好";
        let bytes = text.as_bytes(); // E4 BD A0 E5 A5 BD

        let mut buf = String::new();
        let mut rem = Vec::new();

        // Split in the middle: first char complete + 1 byte of second
        append_utf8_safe(&mut buf, &mut rem, &bytes[..4]);
        assert_eq!(buf, "你");
        assert_eq!(rem.len(), 1);

        // Remaining 2 bytes complete second char
        append_utf8_safe(&mut buf, &mut rem, &bytes[4..]);
        assert_eq!(buf, "你好");
        assert!(rem.is_empty());
    }

    #[test]
    fn empty_chunks_are_harmless() {
        let mut buf = String::new();
        let mut rem = Vec::new();

        append_utf8_safe(&mut buf, &mut rem, b"");
        assert_eq!(buf, "");
        assert!(rem.is_empty());

        append_utf8_safe(&mut buf, &mut rem, b"ok");
        assert_eq!(buf, "ok");

        append_utf8_safe(&mut buf, &mut rem, b"");
        assert_eq!(buf, "ok");
    }

    #[test]
    fn sse_json_with_chinese_split_at_boundary() {
        // Simulates an SSE data line with Chinese content split across chunks
        let json_line = "data: {\"text\":\"你好\"}\n\n";
        let bytes = json_line.as_bytes();

        // Find where "你" starts in the byte stream and split there
        let ni_start = bytes.windows(3).position(|w| w == "你".as_bytes()).unwrap();
        let split_point = ni_start + 1; // split inside "你"

        let mut buf = String::new();
        let mut rem = Vec::new();

        append_utf8_safe(&mut buf, &mut rem, &bytes[..split_point]);
        append_utf8_safe(&mut buf, &mut rem, &bytes[split_point..]);

        assert_eq!(buf, json_line);
        assert!(rem.is_empty());

        // Verify the buffer can be parsed as SSE with valid JSON
        let data = strip_sse_field(buf.lines().next().unwrap(), "data").unwrap();
        let parsed: serde_json::Value = serde_json::from_str(data).unwrap();
        assert_eq!(parsed["text"], "你好");
    }

    #[test]
    fn invalid_bytes_flushed_immediately_not_accumulated() {
        // 0xFF is never valid in UTF-8 – it should be replaced immediately,
        // not stashed in remainder.
        let mut buf = String::new();
        let mut rem = Vec::new();

        // "hi" + invalid byte + "ok"
        append_utf8_safe(&mut buf, &mut rem, b"hi\xFFok");
        assert!(
            rem.is_empty(),
            "remainder should be empty after invalid byte"
        );
        assert!(buf.contains("hi"), "valid prefix must be present");
        assert!(buf.contains("ok"), "valid suffix must be present");
        assert!(buf.contains('\u{FFFD}'), "invalid byte must produce U+FFFD");
    }

    #[test]
    fn invalid_byte_in_slow_path_flushed_immediately() {
        let mut buf = String::new();
        let mut rem = Vec::new();

        // Prime remainder with an incomplete sequence (first byte of "你")
        append_utf8_safe(&mut buf, &mut rem, &"你".as_bytes()[..1]);
        assert_eq!(rem.len(), 1);

        // Next chunk starts with an invalid byte – the stale remainder and the
        // invalid byte should both be flushed, not accumulated.
        append_utf8_safe(&mut buf, &mut rem, b"\xFFworld");
        assert!(rem.is_empty(), "remainder should be empty");
        assert!(
            buf.contains("world"),
            "valid data after invalid byte must appear"
        );
    }

    #[test]
    fn defensive_guard_flushes_oversized_remainder() {
        let mut buf = String::new();
        let mut rem = Vec::new();

        // Manually inject 4 invalid bytes into remainder to trigger the >3 guard.
        // This can't happen with well-formed UTF-8, but tests the safety net.
        rem.extend_from_slice(b"\x80\x80\x80\x80");
        assert_eq!(rem.len(), 4);

        append_utf8_safe(&mut buf, &mut rem, b"hello");
        // The 4 invalid bytes should have been flushed lossy, then "hello" decoded.
        assert!(rem.is_empty(), "remainder must be empty after guard flush");
        assert!(
            buf.contains("hello"),
            "valid data after guard flush must appear"
        );
        // The 4 invalid bytes each produce a U+FFFD
        let replacement_count = buf.chars().filter(|&c| c == '\u{FFFD}').count();
        assert_eq!(
            replacement_count, 4,
            "each invalid byte should produce one U+FFFD"
        );
    }

    #[test]
    fn limits_apply_per_event_and_inspection_recovers_after_overflow() {
        let small = b"data: ok

";
        let mut stream = SseBuffer::with_max_pending_bytes(16);
        let batch = small.repeat(100);
        stream.push_bytes(&batch).unwrap();
        let mut count = 0;
        while stream.next_block().is_some() {
            count += 1;
        }
        assert_eq!(count, 100);
        stream.inspect_bytes(b"data: this event is too large");
        stream.inspect_bytes(
            b"\r
",
        );
        stream.inspect_bytes(
            b"\r
data: ok

",
        );
        assert_eq!(stream.dropped_oversized_events(), 1);
        assert_eq!(stream.next_block(), Some("data: ok"));
        assert!(stream.next_block().is_none());
        assert!(
            stream.push_bytes(&[b'x'; 17]).is_err(),
            "conversion cannot drop tool arguments silently"
        );
    }
}
