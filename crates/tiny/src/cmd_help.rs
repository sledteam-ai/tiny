//! Curated and complete command references for the invoking tab.

use super::{CmdArgs, TINY_IRC_CMDS, find_client, sledteam};
use crate::ui::UI;
use libtiny_common::{CommandInfo, MsgTarget};

fn print_command_infos<T: std::fmt::Display>(ui: &UI, infos: impl Iterator<Item = CommandInfo<T>>) {
    for info in infos {
        ui.add_client_msg(
            &format!("{:<45} - {}", info.usage, info.summary),
            &MsgTarget::CurrentTab,
        );
    }
}

pub(super) fn print_sledteam_help(args: CmdArgs) {
    let CmdArgs {
        ui, src, clients, ..
    } = args;
    if let Some(client) = find_client(clients, src.serv_name()) {
        crate::sledserv::catalogue::request(ui, client, &src);
    }
    fn entry(ui: &UI, info: CommandInfo<impl std::fmt::Display>) {
        ui.add_client_msg(
            &format!("{:<33} - {}", info.usage, info.summary),
            &MsgTarget::CurrentTab,
        );
    }

    fn heading(ui: &UI, heading: &str) {
        ui.add_client_msg(&format!("\x02{heading}\x0f"), &MsgTarget::CurrentTab);
    }

    let commands = crate::command_metadata::sledteam_commands();
    let command = |name| *commands.iter().find(|info| info.name == name).unwrap();

    entry(ui, command("help"));

    ui.add_client_msg("", &MsgTarget::CurrentTab);
    heading(ui, "Terrain");
    entry(ui, command("ets"));
    entry(ui, command("hint"));
    entry(ui, command("expedition list"));
    entry(ui, command("trail list"));
    entry(ui, command("span list"));
    for info in ui.catalogues.entries(&src) {
        entry(ui, info);
    }

    ui.add_client_msg("", &MsgTarget::CurrentTab);
    heading(ui, "Session");
    entry(ui, command("clear"));
    entry(ui, command("switch"));
    entry(ui, command("close"));
    entry(ui, command("quit"));

    ui.add_client_msg("", &MsgTarget::CurrentTab);
    heading(ui, "Sled");
    entry(ui, command("reload"));
    entry(ui, command("shutdown"));
}

pub(super) fn print_full_help(args: CmdArgs) {
    let CmdArgs {
        ui, src, clients, ..
    } = args;
    if let Some(client) = find_client(clients, src.serv_name()) {
        crate::sledserv::catalogue::request(ui, client, &src);
    }
    ui.add_client_msg("Tiny / IRC Commands:", &MsgTarget::CurrentTab);
    print_command_infos(
        ui,
        libtiny_tui::command_infos()
            .iter()
            .copied()
            .chain(TINY_IRC_CMDS.iter().map(|cmd| cmd.info())),
    );
    ui.add_client_msg("", &MsgTarget::CurrentTab);
    ui.add_client_msg("Sledteam Commands:", &MsgTarget::CurrentTab);
    print_command_infos(ui, sledteam::commands().map(|cmd| cmd.info()));
    print_command_infos(ui, ui.catalogues.entries(&src).into_iter());
}
