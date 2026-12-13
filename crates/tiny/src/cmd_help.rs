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

pub(super) fn open_command_help(args: CmdArgs) {
    let CmdArgs {
        ui, src, clients, ..
    } = args;
    if let Some(client) = find_client(clients, src.serv_name()) {
        crate::sledserv::catalogue::request(ui, client, &src);
    }
    ui.open_command_help(src);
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
