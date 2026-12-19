//! Serialise ordered Channel assignments without exceeding IRC's frame limit.
use libtiny_common::ChanNameRef;

/// Each Channel is kept intact. The resulting string can be queued as one
/// transport write, with each JOIN command forming a separate IRC frame.
pub fn join<'a, I>(chans: I) -> String
where
    I: Iterator<Item = &'a ChanNameRef> + 'a,
{
    const PREFIX: &str = "JOIN ";
    const END: &str = "\r\n";
    const MAX_FRAME: usize = 512;
    let mut wire = String::from(PREFIX);
    let mut frame_len = PREFIX.len();
    for channel in chans.map(ChanNameRef::display) {
        if frame_len > PREFIX.len() {
            if frame_len + 1 + channel.len() + END.len() > MAX_FRAME {
                wire.push_str(END);
                wire.push_str(PREFIX);
                frame_len = PREFIX.len();
            } else {
                wire.push(',');
                frame_len += 1;
            }
        }
        wire.push_str(channel);
        frame_len += channel.len();
    }
    wire.push_str(END);
    wire
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terrain_assignments_cross_the_wire_limit_without_losing_order() {
        let channels: Vec<_> = (0..41).map(|n| format!("#01J{n:023}")).collect();
        let wire = join(channels.iter().map(|channel| ChanNameRef::new(channel)));
        let frames: Vec<_> = wire.split_inclusive("\r\n").collect();
        assert_eq!(frames.len(), 3);
        assert!(frames.iter().all(|frame| frame.len() <= 512));
        assert_eq!(
            frames
                .iter()
                .flat_map(|frame| frame
                    .strip_prefix("JOIN ")
                    .unwrap()
                    .strip_suffix("\r\n")
                    .unwrap()
                    .split(','))
                .collect::<Vec<_>>(),
            channels.iter().map(String::as_str).collect::<Vec<_>>()
        );
        assert_eq!(
            join([ChanNameRef::new("#a"), ChanNameRef::new("#b")].into_iter()),
            "JOIN #a,#b\r\n"
        );
    }
}
