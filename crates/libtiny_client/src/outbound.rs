//! Atomic outbound multiline submission: validate the complete batch before enqueueing it.

use crate::{Client, Cmd, wire};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MultilineError {
    Unavailable,
    CannotFrame { max_bytes: usize, max_lines: usize },
}

impl Client {
    pub fn echo_message(&self) -> bool {
        self.state.echo_message()
    }

    /// Send composed lines as one logical message. Single lines may also use
    /// this framing when ordinary PRIVMSG would require fragmentation.
    pub fn try_multiline_privmsg(
        &mut self,
        target: &str,
        lines: &[String],
    ) -> Result<(), MultilineError> {
        let (max_bytes, max_lines) = self
            .state
            .multiline_limits()
            .ok_or(MultilineError::Unavailable)?;
        let reference = self.state.next_batch_reference();
        let msg = wire::multiline_privmsg(target, lines, &reference, max_bytes, max_lines).ok_or(
            MultilineError::CannotFrame {
                max_bytes,
                max_lines,
            },
        )?;
        self.msg_chan.try_send(Cmd::Msg(msg)).unwrap();
        Ok(())
    }

    /// Returns whether the complete batch was enqueued.
    pub fn multiline_privmsg(&mut self, target: &str, lines: &[String]) -> bool {
        self.try_multiline_privmsg(target, lines).is_ok()
    }
}
