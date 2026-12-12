//! Curated Sledteam-facing slash-command metadata.
//!
//! This is deliberately separate from Tiny's complete command inventory: `/help` and the input
//! completion pane use this catalog, while `/??` continues to describe every executable command.

use libtiny_common::CommandInfo;

pub(crate) static SLEDTEAM_COMMANDS: [CommandInfo; 12] = [
    CommandInfo::new("hint", "/hint", "Explain this channel’s purpose"),
    CommandInfo::new("help", "/help, /?", "Show Sledteam commands"),
    CommandInfo::new("ets", "/ets", "Browse Expeditions, Trails and Spans"),
    CommandInfo::new("expedition list", "/expedition list", "List Expeditions"),
    CommandInfo::new("trail list", "/trail list [<expedition>]", "List Trails"),
    CommandInfo::new(
        "span list",
        "/span list [<trail>|<expedition>/<trail>/]",
        "List Spans",
    ),
    CommandInfo::new("clear", "/clear", "Clear screen above cursor"),
    CommandInfo::new("switch", "/switch <tab>", "Switch to another named tab"),
    CommandInfo::new("close", "/close [reason]", "Close the current tab"),
    CommandInfo::new(
        "quit",
        "/quit [reason]",
        "Exit this Sled session without shutting down Sledteam",
    ),
    CommandInfo::new("reload", "/reload", "Reload configuration"),
    CommandInfo::new("shutdown", "/shutdown", "Shut down the Sledteam system"),
];

pub(crate) fn sledteam_commands() -> &'static [CommandInfo] {
    &SLEDTEAM_COMMANDS
}
