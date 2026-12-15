# tiny - Yet another terminal IRC client

tiny is an IRC client written in Rust.

<p float="left" align="middle">
  <img src="/assets/tiny.png" width="430" />
  <img src="/assets/tiny_mac.png" width="430" />
  <img src="https://user-images.githubusercontent.com/448274/73597059-47e71380-4539-11ea-844d-0ec260691911.png" width="430" />
</p>

## Features

- Clean UI: consecutive join/part/quit messages are shown in a single line, time
  stamps for a message is omitted if it's the same as the message before.
  (inspired by [irc-core](https://github.com/glguy/irc-core))

- All mentions to the user are collected in a "mentions" tab, including server
  and channel information. "mentions" tab solves the problem of missing mentions
  to you in channels after hours of inactivity.

- Mentions to the user in a channel is highlighted (the channel tab is also
  highlighted in the tab list)

- Simple config file format for automatically connecting to servers, joining
  channels, registering the nickname etc. See [configuration
  section](#configuration) below.

- Nick tab-completion in channels

- Nicks in channels are colored.

- Disconnect detection and automatic reconnects. You can keep tiny running on
  your laptop and it automatically reconnects after a sleep etc.

- Configurable key bindings inspired by terminal emulators and vim. See [key
  bindings section](#key-bindings) below.

- Configurable colors

- SASL authentication

- Configurable desktop notifications on new messages (opt-in feature behind a
  feature flag, see below)

- znc compatible

- TLS support

## Installation

tiny works on Linux and OSX. Windows users can run it under Windows Subsystem
for Linux.

For pre-built binaries see [releases]. To build from source make sure you have
Rust 1.48 or newer. By default tiny uses [rustls] for TLS support, and desktop
notifications are disabled.

[releases]: https://github.com/osa1/tiny/releases
[rustls]: https://github.com/ctz/rustls

- To use system TLS library (OpenSSL or LibreSSL), add `--no-default-features
  --features=tls-native` to the command you're using. Note that this requires
  OpenSSL or LibreSSL headers and runtime libraries on Linux.

- To enable desktop notifications add `--features=desktop-notifications`. This
  requires libdbus on Linux.

To install in a clone:

```
cargo install --path crates/tiny
```

If you don't want to clone the repo, you can use

```
cargo install --git https://github.com/osa1/tiny
```

If you have an older version installed, add `--force` to the command you're
using.

Arch Linux users can install the latest [stable] and [development] versions
of tiny through the AUR.

[stable]: https://aur.archlinux.org/packages/tiny/
[development]: https://aur.archlinux.org/packages/tiny-git/

tiny is tested on Linux and OSX.

## Configuration

Sledteam stores IRC preferences in `settings/irc.toml` under its configuration
root. The client accepts `--config <path>` to select a file. If the selected file
is absent, the client creates a default settings file and exits.

The dark theme is the default. Set `theme = "light"` for the light palette.
A `[colors]` table can override individual styles.

```toml
theme = "light"

[colors.timestamp]
fg = "gray"
bg = "black"
```

For an additional IRC connection, add a `[[servers]]` entry. Optional settings
include TLS, autojoin, nicknames, real name, and authentication. Password fields
accept either a string or a table with a `command` string. The client runs the
command and uses its last output line as the password.

```toml
[[servers]]
addr = "irc.example.org"
port = 6697
tls = true
nicks = ["my_nick", "my_fallback_nick"]
realname = "My Name"
join = ["#example"]

[servers.sasl]
username = "my_nick"
password = { command = 'pass show "my irc password"' }
```

Positional arguments select configured servers by substring of the address. With
no positional arguments, all servers eligible for autoconnect are opened.

### Sending compositions

Short single lines use ordinary PRIVMSG. With negotiated IRCv3 `batch` and
`draft/multiline` support, long single lines and multiline composer submissions
travel as one logical message. Fragmentation preserves Unicode, whitespace,
blank lines and explicit newlines within the server's byte and fragment limits.
Ordinary IRC sessions retain separate-PRIVMSG fallback when a batch cannot be sent.

### Sledteam launch sessions

Sled supplies the Vocal endpoint, startup Channels and participant labels at
launch. The IRC client registers a unique nickname for each managed connection.
The musher's display label comes from their configured username.

Launch channels use `#<ULID>` for routing. The Expedition appears as `camp`,
and Trail and Span tabs show their supplied names. Conversation and queries
show participant labels. Use `/msg` or a channel addressing prefix with a unique
label. Use `/names` to inspect canonical nicknames when labels are shared.
Nickname completion inserts the transport nickname.

For conversational terrain and managed direct messages, the client restores a
composition to the composer when the negotiated multiline capability or limits
cannot carry it intact. Use `C-s` to retry after editing.

## Key bindings

Override shortcuts in `[key_map]` in `settings/irc.toml`. Use `"disable"` to
unbind a shortcut. Actions with arguments use inline tables, for example
`alt_1 = { tab_goto = "1" }`.

Default key bindings:

- `C-a`/`C-e` move cursor to beginning/end in the input field

- `C-k` delete rest of the line

- `C-w` delete a word backwards

- `C-left`/`C-right` move one word backward/forward

- `page up`/`page down`, `shift-up`/`shift-down`, or `C-u`/`C-d` to scroll

- Shift+Left/Right selects the previous/next Channel. Ctrl+P/N does the same.

- `C-c enter` quit (asks for confirmation)

- `alt-{1,9}` switch to nth tab

- `alt-{char}` switch to next tab with underlined `char`

- `alt-0` switch to last tab

- `Tab` switch focus between the single-line input and multiline composer
- `C-s` send the multiline composer (`Enter` adds a line)

## Commands

Commands start with `/` character.

- `/help` or `/?` opens a floating window with the applicable Sledteam commands.
  Help and completion use the same commands for the current conversation.
  For a command with subcommands, select its top-level name first. For example,
  selecting `/trail` offers `hike`. Select `hike` to enter the Trail name.
  Press F2 to open navigation help from command help or from a conversation
  using Sledteam’s key bindings. Press Esc to close either window and return to
  the conversation.
- `/??` prints the extended IRC and Sledteam command reference.

- `/msg <nick> <message>`: Send a message to a user. Creates a new tab.

- `/join <channel>`: Join to a channel

- `/connect <hostname>:<port>`: Connect to a server. Uses `defaults` in the
  config file for the nickname, real name, startup Channels, and TLS.

- `/connect`: Reconnect to the current server.

- `/away <msg>`: Set away status

- `/away`: Remove away status

- `/nick <nick>`: Change nick

- `/names`: List all nicks in the current channel. You can use `/names <nick>` to
  check if a specific nick is in the channel.

- `/clear`: Clears tab contents

- `/ignore`: Ignore `join/quit` messages in a channel. Running this command in
  a server tab applies it to all channels of that server. You can check your
  ignore state in the status line.

- `/notify [off|mentions|messages]`: Enable and disable desktop notifications.
  Running this command in a server tab applies it to all channels of that
  server. You can check your notify state in the status line.

- `/quit`: Quit. You can use `/quit <reason>` to send a goodbye message.

## Server commands

For commands not supported by tiny as a slash command, sending the command in
the server tab will send the message directly to the server.

### Examples:

- `LIST` will list all channels on the server
- `MOTD` will display the server Message of the Day
- `RULES` will display server rules
- etc...

## Community

Join us at #tiny in [irc.oftc.net][oftc] to chat about anything related to tiny!

[oftc]: https://www.oftc.net/
