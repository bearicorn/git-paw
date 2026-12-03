//! The asciinema v2 recording format of a terminal capture (`<branch>.cast`).
//!
//! Pure: it turns bytes and elapsed times into recording lines, and
//! recording text back into the output it holds. Reading the surface, the
//! clock and the file is [`crate::commands::record`]'s work.
//!
//! A recording is a JSON header line followed by one event line each:
//! `[elapsed, "o", data]` for output, `[elapsed, "r", "<cols>x<rows>"]` for
//! a size change.

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// The asciinema format version written and read.
const VERSION: u8 = 2;

/// A recording's header line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Header {
    /// Always [`VERSION`].
    pub version: u8,
    /// Surface columns when the recording started.
    pub width: u16,
    /// Surface rows when the recording started.
    pub height: u16,
    /// Unix seconds when the recording started; every event's elapsed time
    /// counts from here.
    pub timestamp: u64,
}

impl Header {
    /// A header for a `width` × `height` surface whose recording starts at
    /// `timestamp` Unix seconds.
    #[must_use]
    pub fn new(width: u16, height: u16, timestamp: u64) -> Self {
        Self {
            version: VERSION,
            width,
            height,
            timestamp,
        }
    }

    /// The header as one line, without the newline.
    #[must_use]
    pub fn encode(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// The header `line` holds, or `None` when it is not a v2 header with
    /// a size and a timestamp.
    #[must_use]
    pub fn parse(line: &str) -> Option<Self> {
        serde_json::from_str::<Self>(line)
            .ok()
            .filter(|h| h.version == VERSION)
    }
}

/// Seconds with microsecond precision, as event lines carry them.
fn seconds(elapsed: Duration) -> f64 {
    // Whole microseconds, so the line never carries float noise.
    #[allow(clippy::cast_precision_loss)]
    let micros = elapsed.as_micros() as f64;
    micros / 1_000_000.0
}

fn event(elapsed: Duration, code: &str, data: &str) -> String {
    serde_json::to_string(&(seconds(elapsed), code, data)).unwrap_or_default()
}

/// Turns a surface's output reads into event lines.
///
/// Holds back the start of a UTF-8 character that a read split, so it is
/// emitted whole with the next read, and keeps elapsed times from going
/// backwards.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Encoder {
    pending: Vec<u8>,
    last: Duration,
}

impl Encoder {
    /// An encoder whose first event is timed no earlier than `last`, the
    /// elapsed time of the recording's latest event.
    #[must_use]
    pub fn after(last: Duration) -> Self {
        Self {
            pending: Vec::new(),
            last,
        }
    }

    fn stamp(&mut self, elapsed: Duration) -> Duration {
        self.last = self.last.max(elapsed);
        self.last
    }

    /// The output event line for the read `chunk` at `elapsed`, without the
    /// newline; `None` when the read held only the start of a character.
    pub fn output(&mut self, chunk: &[u8], elapsed: Duration) -> Option<String> {
        self.pending.extend_from_slice(chunk);
        let data = take_utf8(&mut self.pending);
        if data.is_empty() {
            return None;
        }
        let at = self.stamp(elapsed);
        Some(event(at, "o", &data))
    }

    /// The output event for a character still incomplete when the stream
    /// ended, as U+FFFD; `None` when nothing is held back.
    pub fn finish(&mut self, elapsed: Duration) -> Option<String> {
        if self.pending.is_empty() {
            return None;
        }
        let data = String::from_utf8_lossy(&std::mem::take(&mut self.pending)).into_owned();
        let at = self.stamp(elapsed);
        Some(event(at, "o", &data))
    }

    /// The resize event line for a `cols` × `rows` surface at `elapsed`.
    pub fn resize(&mut self, cols: u16, rows: u16, elapsed: Duration) -> String {
        let at = self.stamp(elapsed);
        event(at, "r", &format!("{cols}x{rows}"))
    }
}

/// Drains the decodable prefix of `bytes` as text, invalid bytes as U+FFFD,
/// leaving only an incomplete trailing character behind.
fn take_utf8(bytes: &mut Vec<u8>) -> String {
    let mut out = String::new();
    let mut rest = bytes.as_slice();
    loop {
        match std::str::from_utf8(rest) {
            Ok(valid) => {
                out.push_str(valid);
                rest = &[];
                break;
            }
            Err(e) => {
                let (valid, after) = rest.split_at(e.valid_up_to());
                out.push_str(std::str::from_utf8(valid).unwrap_or_default());
                // `None`: a character the next read completes.
                let Some(bad) = e.error_len() else {
                    rest = after;
                    break;
                };
                out.push(char::REPLACEMENT_CHARACTER);
                rest = &after[bad..];
            }
        }
    }
    let kept = rest.to_vec();
    *bytes = kept;
    out
}

/// What an existing capture file allows the recorder to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Existing {
    /// Nothing is there: start a new recording.
    Fresh,
    /// A recording: append to it.
    Continue {
        /// Its header.
        header: Header,
        /// The elapsed time of its latest event.
        last: Duration,
    },
    /// Something other than a recording: leave it alone.
    Corrupt,
}

/// Classifies the current `contents` of a capture file.
#[must_use]
pub fn existing(contents: &str) -> Existing {
    if contents.is_empty() {
        return Existing::Fresh;
    }
    let mut lines = contents.lines();
    let Some(header) = lines.next().and_then(Header::parse) else {
        return Existing::Corrupt;
    };
    let last = lines
        .filter_map(event_time)
        .fold(Duration::ZERO, Duration::max);
    Existing::Continue { header, last }
}

fn parse_event(line: &str) -> Option<(f64, String, serde_json::Value)> {
    serde_json::from_str(line).ok()
}

fn event_time(line: &str) -> Option<Duration> {
    parse_event(line).and_then(|(t, _, _)| Duration::try_from_secs_f64(t).ok())
}

/// The output a recording holds: its output events' data in file order,
/// without the header, timing or other events. A line that is not an event
/// (a torn last line) is skipped.
#[must_use]
pub fn output_data(recording: &str) -> String {
    recording
        .lines()
        .skip(1)
        .filter_map(parse_event)
        .filter(|(_, code, _)| code == "o")
        .filter_map(|(_, _, data)| data.as_str().map(str::to_owned))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: f64) -> Duration {
        Duration::from_secs_f64(secs)
    }

    /// The `[elapsed, code, data]` of an event line.
    fn decode(line: &str) -> (f64, String, String) {
        let (t, code, data) = parse_event(line).expect(line);
        (t, code, data.as_str().unwrap().to_owned())
    }

    #[test]
    fn header_written_first() {
        let line = Header::new(120, 40, 1_700_000_000).encode();
        let json: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(json["version"], 2);
        assert_eq!(json["width"], 120);
        assert_eq!(json["height"], 40);
        assert_eq!(json["timestamp"], 1_700_000_000);
        assert_eq!(
            Header::parse(&line),
            Some(Header::new(120, 40, 1_700_000_000))
        );
    }

    #[test]
    fn output_events_carry_ansi_codes_exactly() {
        let mut enc = Encoder::default();
        let lines = [
            enc.output(b"\x1b[31mred ", at(0.1)).unwrap(),
            enc.output(b"text\x1b[0m", at(0.2)).unwrap(),
        ];
        let recording = format!(
            "{}\n{}\n{}\n",
            Header::new(80, 24, 1).encode(),
            lines[0],
            lines[1]
        );
        assert_eq!(output_data(&recording), "\x1b[31mred text\x1b[0m");
    }

    #[test]
    fn split_utf8_character_emitted_whole() {
        let e = "é".as_bytes();
        let mut enc = Encoder::default();
        assert_eq!(
            enc.output(&[b'a', e[0]], at(0.1)).map(|l| decode(&l).2),
            Some("a".into())
        );
        assert_eq!(
            enc.output(&e[1..], at(0.2)).map(|l| decode(&l).2),
            Some("é".into())
        );

        // A read holding only the first byte emits nothing yet.
        let mut enc = Encoder::default();
        assert_eq!(enc.output(&e[..1], at(0.1)), None);
        assert_eq!(
            enc.output(&e[1..], at(0.2)).map(|l| decode(&l).2),
            Some("é".into())
        );
    }

    #[test]
    fn invalid_bytes_become_replacement_characters() {
        let mut enc = Encoder::default();
        let line = enc.output(b"a\xffb\xc3(", at(0.1)).unwrap();
        assert_eq!(decode(&line).2, "a\u{fffd}b\u{fffd}(");
        // A character still incomplete at the end of the stream.
        assert_eq!(enc.output(&[0xe2, 0x82], at(0.2)), None);
        assert_eq!(decode(&enc.finish(at(0.3)).unwrap()).2, "\u{fffd}");
        assert_eq!(enc.finish(at(0.4)), None);
    }

    #[test]
    fn elapsed_time_is_non_decreasing() {
        let mut enc = Encoder::after(at(5.0));
        let times: Vec<f64> = [4.0, 6.0, 5.5, 7.25]
            .into_iter()
            .map(|t| decode(&enc.output(b"x", at(t)).unwrap()).0)
            .collect();
        assert_eq!(times, [5.0, 6.0, 6.0, 7.25]);
    }

    #[test]
    fn elapsed_time_has_microsecond_precision() {
        let mut enc = Encoder::default();
        let line = enc
            .output(b"x", Duration::from_nanos(1_234_567_890))
            .unwrap();
        assert_eq!(decode(&line).0, 1.234_567);
    }

    #[test]
    fn existing_recording_is_continued_from_its_latest_event() {
        let recording = format!(
            "{}\n[1.5,\"o\",\"a\"]\n[3.25,\"o\",\"b\"]\n",
            Header::new(80, 24, 1_000).encode()
        );
        assert_eq!(
            existing(&recording),
            Existing::Continue {
                header: Header::new(80, 24, 1_000),
                last: at(3.25),
            }
        );
        assert_eq!(existing(""), Existing::Fresh);
    }

    #[test]
    fn size_change_recorded_on_reopen() {
        let mut enc = Encoder::after(at(3.25));
        let (t, code, data) = decode(&enc.resize(120, 40, at(600.0)));
        assert_eq!((t, code.as_str(), data.as_str()), (600.0, "r", "120x40"));
    }

    #[test]
    fn corrupt_existing_file_is_detected() {
        for contents in [
            "plain terminal bytes\n",
            "{\"version\":1,\"width\":80,\"height\":24,\"timestamp\":1}\n",
            "{\"version\":2,\"width\":80,\"height\":24}\n",
            "\n",
        ] {
            assert_eq!(existing(contents), Existing::Corrupt, "{contents:?}");
        }
    }

    #[test]
    fn output_data_skips_header_resizes_and_torn_lines() {
        let recording = format!(
            "{}\n[0.1,\"o\",\"ab\"]\n[0.2,\"r\",\"100x30\"]\n[0.3,\"o\",\"\\u001b[2J\"]\n[0.4,\"o\",\"cd\"]\n[0.5,\"o\",\"tor",
            Header::new(80, 24, 1).encode()
        );
        assert_eq!(output_data(&recording), "ab\x1b[2Jcd");
    }
}
