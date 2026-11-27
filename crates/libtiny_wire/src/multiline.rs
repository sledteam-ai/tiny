/// Build one client-initiated IRCv3 `draft/multiline` batch, including a single
/// logical line. Callers select ordinary PRIVMSG for short single lines.
/// Fragments of a logical line concatenate without newlines; separate entries
/// retain explicit newline boundaries, including empty entries.
///
/// Returns `None` when the logical message cannot be represented within the
/// server's advertised reconstructed byte/fragment limits or IRC's 512-byte
/// wire-line limit.
pub fn multiline_privmsg(
    msgtarget: &str,
    lines: &[String],
    reference: &str,
    max_bytes: usize,
    max_lines: usize,
) -> Option<String> {
    if lines.is_empty()
        || lines.iter().all(String::is_empty)
        || lines.iter().any(|line| line.contains(['\r', '\n']))
        || reference.is_empty()
        || !reference.bytes().all(|byte| byte.is_ascii_alphanumeric())
    {
        return None;
    }

    let reconstructed_bytes = lines
        .iter()
        .try_fold(lines.len() - 1, |len, line| len.checked_add(line.len()))?;
    if reconstructed_bytes > max_bytes {
        return None;
    }

    let opening = format!("BATCH +{reference} draft/multiline {msgtarget}\r\n");
    let closing = format!("BATCH -{reference}\r\n");
    if opening.len() > 512 || closing.len() > 512 {
        return None;
    }

    let plain_prefix = format!("@batch={reference} PRIVMSG {msgtarget} :");
    let concat_prefix = format!("@batch={reference};draft/multiline-concat PRIVMSG {msgtarget} :");
    let plain_capacity = 512usize.checked_sub(plain_prefix.len() + 2)?;
    let concat_capacity = 512usize.checked_sub(concat_prefix.len() + 2)?;
    if plain_capacity == 0 || concat_capacity == 0 {
        return None;
    }

    let mut fragments = Vec::new();
    for line in lines {
        if line.is_empty() {
            fragments.push((false, ""));
            continue;
        }

        let mut remaining = line.as_str();
        let mut concat = false;
        while !remaining.is_empty() {
            let capacity = if concat {
                concat_capacity
            } else {
                plain_capacity
            };
            let mut split_at = remaining.len().min(capacity);
            while !remaining.is_char_boundary(split_at) {
                split_at -= 1;
            }
            if split_at == 0 {
                return None;
            }
            let (fragment, rest) = remaining.split_at(split_at);
            fragments.push((concat, fragment));
            remaining = rest;
            concat = true;
        }
    }

    if fragments.len() > max_lines {
        return None;
    }

    let mut wire = opening;
    for (concat, fragment) in fragments {
        let prefix = if concat {
            &concat_prefix
        } else {
            &plain_prefix
        };
        wire.push_str(prefix);
        wire.push_str(fragment);
        wire.push_str("\r\n");
    }
    wire.push_str(&closing);
    Some(wire)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{cap_ls, privmsg};
    #[test]
    fn single_line_fragment_limits_and_invalid_compositions() {
        let lines = vec![format!("  {}  ", "é🙂".repeat(200))];
        let wire = multiline_privmsg("#tiny", &lines, "tiny1", lines[0].len(), 10).unwrap();
        let count = wire
            .lines()
            .filter(|line| line.contains(" PRIVMSG "))
            .count();
        assert!(count > 1);
        assert!(wire.split_inclusive("\r\n").all(|line| line.len() <= 512));
        assert!(multiline_privmsg("#tiny", &lines, "tiny1", lines[0].len(), count).is_some());
        assert!(multiline_privmsg("#tiny", &lines, "tiny1", lines[0].len() - 1, count).is_none());
        assert!(multiline_privmsg("#tiny", &lines, "tiny1", lines[0].len(), count - 1).is_none());
        let mut reconstructed = String::new();
        for (index, fragment) in wire
            .lines()
            .filter(|line| line.starts_with('@'))
            .enumerate()
        {
            let mut bytes = format!("{fragment}\r\n").into_bytes();
            let parsed = crate::parse_irc_msg(&mut bytes).unwrap().unwrap();
            assert_eq!(parsed.tag("draft/multiline-concat").is_some(), index > 0);
            let crate::Cmd::PRIVMSG { msg, .. } = parsed.cmd else {
                panic!("not PRIVMSG")
            };
            reconstructed.push_str(&msg);
        }
        assert_eq!(reconstructed, lines[0]);
        for invalid in [
            vec![],
            vec![String::new()],
            vec![String::new(), String::new()],
            vec!["a\nb".into()],
            vec!["a\rb".into()],
        ] {
            assert!(multiline_privmsg("#tiny", &invalid, "tiny1", 16384, 64).is_none());
        }
        assert!(multiline_privmsg("#tiny", &["x".into()], "tiny1", 0, 1).is_none());
        assert!(multiline_privmsg("#tiny", &["x".into()], "tiny1", 1, 0).is_none());
        assert!(multiline_privmsg(&"x".repeat(512), &["x".into()], "tiny1", 16384, 64).is_none());
    }

    #[test]
    fn cap_302_and_single_line_privmsg_wire() {
        assert_eq!(cap_ls(), "CAP LS 302\r\n");
        assert_eq!(privmsg("#tiny", "hello"), "PRIVMSG #tiny :hello\r\n");
        assert!(multiline_privmsg("#tiny", &["hello".to_owned()], "tiny1", 16384, 64).is_some());
    }

    #[test]
    fn two_line_multiline_wire_is_exact() {
        assert_eq!(
            multiline_privmsg(
                "#tiny",
                &["first line".to_owned(), "second line".to_owned()],
                "tiny1",
                16384,
                64,
            ),
            Some(
                concat!(
                    "BATCH +tiny1 draft/multiline #tiny\r\n",
                    "@batch=tiny1 PRIVMSG #tiny :first line\r\n",
                    "@batch=tiny1 PRIVMSG #tiny :second line\r\n",
                    "BATCH -tiny1\r\n",
                )
                .to_owned()
            )
        );
    }

    #[test]
    fn multiline_preserves_blank_lines_exactly() {
        assert_eq!(
            multiline_privmsg(
                "bob",
                &["before".to_owned(), "".to_owned(), "after".to_owned()],
                "tiny2",
                16384,
                64,
            ),
            Some(
                concat!(
                    "BATCH +tiny2 draft/multiline bob\r\n",
                    "@batch=tiny2 PRIVMSG bob :before\r\n",
                    "@batch=tiny2 PRIVMSG bob :\r\n",
                    "@batch=tiny2 PRIVMSG bob :after\r\n",
                    "BATCH -tiny2\r\n",
                )
                .to_owned()
            )
        );
    }

    #[test]
    fn long_logical_line_uses_concat_and_respects_wire_limit() {
        let long_line = "é".repeat(300);
        let wire = multiline_privmsg(
            "#tiny",
            &[long_line.clone(), "tail".to_owned()],
            "tiny3",
            16384,
            64,
        )
        .unwrap();

        assert!(wire.contains("@batch=tiny3;draft/multiline-concat PRIVMSG #tiny :"));
        assert!(wire.split_inclusive("\r\n").all(|line| line.len() <= 512));

        let fragments = wire
            .lines()
            .filter(|line| line.contains(" PRIVMSG "))
            .collect::<Vec<_>>();
        let reconstructed_first = fragments[..2]
            .iter()
            .map(|line| line.split_once(" :").unwrap().1)
            .collect::<String>();
        assert_eq!(reconstructed_first, long_line);
    }

    #[test]
    fn multiline_enforces_reconstructed_byte_and_fragment_limits() {
        let lines = vec!["1234".to_owned(), "5678".to_owned()];
        assert!(multiline_privmsg("#tiny", &lines, "tiny4", 9, 2).is_some());
        assert!(multiline_privmsg("#tiny", &lines, "tiny4", 8, 2).is_none());

        let long_line = "x".repeat(900);
        let lines = vec![long_line, "tail".to_owned()];
        assert!(multiline_privmsg("#tiny", &lines, "tiny5", 16384, 3).is_some());
        assert!(multiline_privmsg("#tiny", &lines, "tiny5", 16384, 2).is_none());
        assert!(multiline_privmsg("#tiny", &lines, "tiny-5", 16384, 64).is_none());
        assert!(multiline_privmsg("#tiny", &lines, "bad_ref", 16384, 64).is_none());
        assert!(multiline_privmsg("#tiny", &lines, "", 16384, 64).is_none());
    }
}
