use crate::{Event, Key};

const SGR_PREFIX: &[u8] = b"\x1b[<";
const LEGACY_PREFIX: &[u8] = b"\x1b[M";

pub(crate) fn has_report_prefix(buf: &[u8]) -> bool {
    buf.starts_with(SGR_PREFIX) || buf.starts_with(LEGACY_PREFIX)
}

// A recognized but incomplete report stays buffered until more bytes arrive.
pub(crate) fn parse_report(buf: &[u8]) -> Option<(Event, usize)> {
    let (button, used) = if let Some(params) = buf.strip_prefix(SGR_PREFIX) {
        let end = params
            .iter()
            .position(|byte| !byte.is_ascii_digit() && *byte != b';');
        let Some(end) = end else {
            // Bound the retained buffer even for malformed reports.
            return (params.len() > 32).then(|| (Event::Unknown(buf.to_vec()), buf.len()));
        };
        let used = SGR_PREFIX.len() + end + usize::from((0x40..=0x7e).contains(&params[end]));
        let mut fields = params[..end].split(|&byte| byte == b';');
        let button = match (fields.next(), fields.next(), fields.next(), fields.next()) {
            (Some(button), Some(x), Some(y), None)
                if params[end] == b'M' && !x.is_empty() && !y.is_empty() =>
            {
                std::str::from_utf8(button)
                    .ok()
                    .and_then(|s| s.parse().ok())
            }
            _ => None,
        };
        (button, used)
    } else {
        // Some terminals support button tracking but use the older three-byte encoding.
        let params = buf.get(LEGACY_PREFIX.len()..LEGACY_PREFIX.len() + 3)?;
        (params[0].checked_sub(32), LEGACY_PREFIX.len() + 3)
    };

    // Ignore modifier bits and consume clicks, releases and horizontal scrolling.
    let event = match button.map(|button| button & !0b0001_1100) {
        Some(64) => Event::Key(Key::MouseWheelUp),
        Some(65) => Event::Key(Key::MouseWheelDown),
        _ => Event::Unknown(buf[..used].to_vec()),
    };
    Some((event, used))
}
