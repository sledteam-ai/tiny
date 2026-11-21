//! Painted focus history for clients that must invalidate transient presentation.
use libtiny_common::MsgSource;

#[derive(Default)]
pub(crate) struct FocusHistory {
    source: Option<MsgSource>,
    revision: u64,
}
impl FocusHistory {
    pub(crate) fn observe(&mut self, source: MsgSource) {
        if self.source.as_ref() != Some(&source) {
            self.revision = self.revision.wrapping_add(1);
            self.source = Some(source);
        }
    }
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }
}
