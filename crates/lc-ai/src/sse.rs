/// A single parsed Server-Sent Event frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}

/// Incremental UTF-8 SSE frame decoder handling arbitrary TCP chunk boundaries,
/// `\r\n` and `\n` line endings, and multi-line `data:` fields.
#[derive(Debug, Default)]
pub struct SseDecoder {
    buffer: Vec<u8>,
    current_event: Option<String>,
    data_lines: Vec<String>,
}

impl SseDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds raw bytes from an HTTP chunk and returns all complete SSE events decoded so far.
    pub fn push_bytes(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        self.buffer.extend_from_slice(chunk);
        let mut out = Vec::new();

        while let Some(newline_idx) = self.buffer.iter().position(|&b| b == b'\n') {
            let raw_line: Vec<u8> = self.buffer.drain(..=newline_idx).collect();
            let trimmed = raw_line
                .strip_suffix(b"\n")
                .unwrap_or(&raw_line);
            let trimmed = trimmed.strip_suffix(b"\r").unwrap_or(trimmed);
            let line = String::from_utf8_lossy(trimmed);
            if let Some(ev) = self.process_line(&line) {
                out.push(ev);
            }
        }

        out
    }

    /// Flushes any trailing buffered event when the underlying stream ends cleanly.
    pub fn finish(&mut self) -> Option<SseEvent> {
        if !self.buffer.is_empty() {
            let tail = std::mem::take(&mut self.buffer);
            let trimmed = tail.strip_suffix(b"\r").unwrap_or(&tail);
            let line = String::from_utf8_lossy(trimmed);
            let _ = self.process_line(&line);
        }
        self.flush_event()
    }

    fn process_line(&mut self, line: &str) -> Option<SseEvent> {
        if line.is_empty() {
            return self.flush_event();
        }
        if line.starts_with(':') {
            return None;
        }
        if let Some(rest) = line.strip_prefix("event:") {
            self.current_event = Some(rest.trim_start().to_owned());
        } else if let Some(rest) = line.strip_prefix("data:") {
            let value = rest.strip_prefix(' ').unwrap_or(rest);
            self.data_lines.push(value.to_owned());
        }
        None
    }

    fn flush_event(&mut self) -> Option<SseEvent> {
        if self.data_lines.is_empty() {
            self.current_event = None;
            return None;
        }
        let data = self.data_lines.join("\n");
        self.data_lines.clear();
        let event = self.current_event.take();
        Some(SseEvent { event, data })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_split_chunks_crlf_and_multiline_data() {
        let mut decoder = SseDecoder::new();
        assert!(
            decoder
                .push_bytes(b"event: content_block_delta\r\nda")
                .is_empty()
        );
        let events = decoder.push_bytes(b"ta: {\"a\":1}\r\ndata: {\"b\":2}\r\n\r\n: keepalive\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event.as_deref(), Some("content_block_delta"));
        assert_eq!(events[0].data, "{\"a\":1}\n{\"b\":2}");

        assert!(decoder.push_bytes(b"data: [DONE]").is_empty());
        let last = decoder.finish();
        assert_eq!(
            last,
            Some(SseEvent {
                event: None,
                data: "[DONE]".to_owned(),
            })
        );
    }
}
