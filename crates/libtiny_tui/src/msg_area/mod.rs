mod buffer;
mod history;
pub(crate) mod line;
mod mutation;
mod state;
mod viewport;

pub(crate) use self::line::{Line, MessageIdentity, SegStyle};
pub(crate) use self::state::{Layout, MsgArea};
