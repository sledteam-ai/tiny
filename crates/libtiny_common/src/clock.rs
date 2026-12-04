use time::{OffsetDateTime, UtcOffset};

pub fn now() -> OffsetDateTime {
    to_local(OffsetDateTime::now_utc())
}

pub fn to_local(timestamp: OffsetDateTime) -> OffsetDateTime {
    UtcOffset::local_offset_at(timestamp)
        .ok()
        .and_then(|offset| timestamp.checked_to_offset(offset))
        .unwrap_or(timestamp)
}
