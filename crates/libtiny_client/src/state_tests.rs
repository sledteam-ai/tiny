use super::{events::parse_servername, *};

fn server_info() -> ServerInfo {
    ServerInfo {
        addr: "irc.example".to_owned(),
        port: 6667,
        tls: false,
        pass: None,
        user: None,
        realname: "Tiny User".to_owned(),
        nicks: vec!["tiny".to_owned()],
        auto_join: Vec::new(),
        nickserv_ident: None,
        sasl_auth: None,
    }
}

fn cap(subcommand: &str, continuation: bool, params: &[&str]) -> Msg {
    Msg {
        tags: Vec::new(),
        pfx: Some(Pfx::Server("irc.example".to_owned())),
        cmd: wire::Cmd::CAP {
            client: "*".to_owned(),
            subcommand: subcommand.to_owned(),
            continuation,
            params: params.iter().map(|param| (*param).to_owned()).collect(),
        },
    }
}

fn update_and_drain(state: &State, mut msg: Msg) -> Vec<String> {
    let (mut snd_ev, _rcv_ev) = tokio::sync::mpsc::channel(10);
    let (mut snd_wire, mut rcv_wire) = tokio::sync::mpsc::channel(10);
    state.update(&mut msg, &mut snd_ev, &mut snd_wire);
    let mut messages = Vec::new();
    while let Ok(message) = rcv_wire.try_recv() {
        messages.push(message);
    }
    messages
}

#[test]
fn auto_join_emits_channel_parameter_after_end_of_motd() {
    let mut info = server_info();
    info.auto_join = vec![ChanName::new("#01M0V5JMEVT2VBP36T2JNZYZ4W".to_owned())];
    let state = State::new(info);
    let end_of_motd = Msg {
        tags: Vec::new(),
        pfx: Some(Pfx::Server("irc.example".to_owned())),
        cmd: wire::Cmd::Reply {
            num: 376,
            params: vec!["tiny".to_owned(), "End of MOTD".to_owned()],
        },
    };

    assert_eq!(
        update_and_drain(&state, end_of_motd),
        vec!["JOIN #01M0V5JMEVT2VBP36T2JNZYZ4W\r\n".to_owned()]
    );
}

#[test]
fn cap_ls_req_ack_negotiates_multiline_and_ends() {
    let state = State::new(server_info());
    assert!(update_and_drain(&state, cap("LS", true, &["batch"])).is_empty());
    assert_eq!(
        update_and_drain(
            &state,
            cap(
                "LS",
                false,
                &["draft/multiline=max-bytes=16384,max-lines=64"],
            ),
        ),
        vec![
            "NICK tiny\r\n".to_owned(),
            "USER tiny 8 * :Tiny User\r\n".to_owned(),
            "CAP REQ :batch draft/multiline\r\n".to_owned(),
        ]
    );
    assert_eq!(state.multiline_limits(), None);

    assert_eq!(
        update_and_drain(&state, cap("ACK", false, &["batch", "draft/multiline"])),
        vec!["CAP END\r\n".to_owned()]
    );
    assert_eq!(state.multiline_limits(), Some((16384, 64)));
}

#[test]
fn unsupported_and_nak_leave_multiline_disabled() {
    let unsupported = State::new(server_info());
    assert_eq!(
        update_and_drain(&unsupported, cap("LS", false, &[])),
        vec![
            "NICK tiny\r\n".to_owned(),
            "USER tiny 8 * :Tiny User\r\n".to_owned(),
            "CAP END\r\n".to_owned(),
        ]
    );
    assert_eq!(unsupported.multiline_limits(), None);

    let nak = State::new(server_info());
    update_and_drain(
        &nak,
        cap(
            "LS",
            false,
            &["batch", "draft/multiline=max-bytes=16384,max-lines=64"],
        ),
    );
    assert_eq!(
        update_and_drain(&nak, cap("NAK", false, &["batch", "draft/multiline"])),
        vec!["CAP END\r\n".to_owned()]
    );
    assert_eq!(nak.multiline_limits(), None);
}

#[test]
fn batch_references_are_valid_and_unique() {
    let state = State::new(server_info());
    let first = state.next_batch_reference();
    state.reset();
    let second = state.next_batch_reference();

    assert_eq!(first, "tiny1");
    assert_eq!(second, "tiny2");
    assert_ne!(first, second);
    assert!(first.bytes().all(|byte| byte.is_ascii_alphanumeric()));
    assert!(second.bytes().all(|byte| byte.is_ascii_alphanumeric()));
}

#[test]
fn test_parse_servername_1() {
    // IRC standard
    let prefix = Some(Pfx::Server("card.freenode.net".to_string()));
    let params = vec![
        "nickname".to_string(),
        "Your host is card.freenode.net[38.229.70.22/6697], running version ircd-seven-1.1.9"
            .to_string(),
    ];
    assert_eq!(
        parse_servername(prefix.as_ref(), &params),
        Some("card.freenode.net".to_owned())
    );

    let prefix = Some(Pfx::Server("coulomb.oftc.net".to_string()));
    let params = vec![
        "nickname".to_string(),
        "Your host is coulomb.oftc.net[109.74.200.93/6697], running version hybrid-7.2.2+oftc1.7.3"
            .to_string(),
    ];
    assert_eq!(
        parse_servername(prefix.as_ref(), &params),
        Some("coulomb.oftc.net".to_owned())
    );

    let prefix = Some(Pfx::Server("irc.eagle.y.se".to_string()));
    let params = vec![
        "nickname".to_string(),
        "Your host is irc.eagle.y.se, running version UnrealIRCd-4.0.18".to_string(),
    ];
    assert_eq!(
        parse_servername(prefix.as_ref(), &params),
        Some("irc.eagle.y.se".to_owned())
    );
}

#[test]
fn test_parse_servername_2() {
    // Gitter variation
    // Msg { pfx: Some(Server("irc.gitter.im")), cmd: Reply { num: 2, params: ["nickname", " 1.10.0"] } }
    let prefix = Some(Pfx::Server("irc.gitter.im".to_string()));
    let params = vec!["nickname".to_string(), " 1.10.0".to_string()];
    assert_eq!(
        parse_servername(prefix.as_ref(), &params),
        Some("irc.gitter.im".to_owned())
    );
}
