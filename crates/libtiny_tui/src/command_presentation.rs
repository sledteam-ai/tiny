//! Base command metadata and per-channel completion entries.

use super::TUI;
use libtiny_common::{ChanNameRef, CommandInfo};

const QUIT_CMD: CommandInfo = CommandInfo::new("quit", "`/quit` or `/quit <reason>`", "Quit tiny");
const CLEAR_CMD: CommandInfo = CommandInfo::new("clear", "`/clear`", "Clears current tab");
const IGNORE_CMD: CommandInfo =
    CommandInfo::new("ignore", "`/ignore`", "Ignore join/quit messages");
pub(super) const NOTIFY_CMD: CommandInfo = CommandInfo::new(
    "notify",
    "`/notify [off|mentions|messages]`",
    "Set channel notifications",
);
pub(super) const SWITCH_CMD: CommandInfo =
    CommandInfo::new("switch", "`/switch <tab name>`", "Switches to tab");
const RELOAD_CMD: CommandInfo = CommandInfo::new("reload", "`/reload`", "Reloads config file");

const TUI_COMMANDS: [CommandInfo; 6] = [
    QUIT_CMD, CLEAR_CMD, IGNORE_CMD, NOTIFY_CMD, SWITCH_CMD, RELOAD_CMD,
];

pub fn command_infos() -> &'static [CommandInfo] {
    &TUI_COMMANDS
}

impl TUI {
    pub fn set_command_completions(&mut self, commands: &'static [CommandInfo]) {
        self.command_completions = commands
            .iter()
            .map(|info| CommandInfo {
                name: info.name.to_owned(),
                usage: info.usage.to_owned(),
                summary: info.summary.to_owned(),
            })
            .collect();
        for tab in &mut self.tabs {
            tab.widget
                .set_command_completions(self.command_completions.clone());
        }
    }

    pub(crate) fn set_channel_commands(
        &mut self,
        serv: &str,
        chan: &ChanNameRef,
        commands: &[CommandInfo<String>],
    ) {
        if let Some(index) = self.find_chan_tab_idx(serv, chan) {
            let all = self
                .command_completions
                .iter()
                .chain(commands)
                .cloned()
                .collect();
            self.tabs[index].widget.set_command_completions(all);
        }
    }
}
