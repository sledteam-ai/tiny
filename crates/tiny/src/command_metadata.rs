//! Curated Sledteam-facing slash-command metadata.
//!
//! This is deliberately separate from Tiny's complete command inventory: `/help` and the input
//! completion pane use this catalog, while `/??` continues to describe every executable command.

use libtiny_common::CommandInfo;

pub(crate) const TERRAIN: &str = "Terrain";
const SESSION: &str = "Session";
const SLED: &str = "Sled";

static SLEDTEAM_COMMANDS: [CommandInfo; 8] = [
    CommandInfo::new("hint", "/hint", "Explain this channel’s purpose").in_section(TERRAIN),
    CommandInfo::new("help", "/help, /?", "Show Sledteam commands"),
    CommandInfo::new("ets", "/ets", "Navigate Expeditions, Trails and Spans").in_section(TERRAIN),
    CommandInfo::new("clear", "/clear", "Clear screen above cursor").in_section(SESSION),
    CommandInfo::new("close", "/close [reason]", "Close the current tab").in_section(SESSION),
    CommandInfo::new(
        "quit",
        "/quit [reason]",
        "Exit this Sled session without shutting down Sledteam",
    )
    .in_section(SESSION),
    CommandInfo::new("reload", "/reload", "Reload configuration").in_section(SLED),
    CommandInfo::new("shutdown", "/shutdown", "Shut down the Sledteam system").in_section(SLED),
];

pub(crate) fn sledteam_commands() -> &'static [CommandInfo] {
    &SLEDTEAM_COMMANDS
}
