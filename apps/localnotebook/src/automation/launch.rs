//! The window's arguments: `--control PORT`, the token its clients must send (`--control-token`)
//! and the automation roots that confine what its control channel may touch. (`--help` and
//! `--version` are answered by `main` before these are read.)

use std::ffi::OsString;

use craft_mcp::automation::{RootFlags, Roots};
use craft_mcp::control_auth::{Token, option_name, take_token_flag};

/// What the window was started with.
#[derive(Debug, Default)]
pub struct Launch {
    /// The loopback control channel's port (`--control PORT`).
    pub control: Option<u16>,
    /// The token the user chose for that channel (`--control-token`); none: the variable, else a
    /// generated one ([`super::control::Control::start`]).
    pub token: Option<Token>,
    /// The folders the control channel's commands may read and write.
    pub roots: RootFlags,
}

/// Whether `arg` begins with `-` and says more than that.
pub fn is_option(arg: &str) -> bool {
    arg.len() > 1 && arg.starts_with('-')
}

/// The roots of `flags`. What begins with `-` is no folder but the next option, whose flag had none, and is not
/// repeated: its value may be the control token.
pub fn roots(flags: &RootFlags) -> Result<Option<Roots>, String> {
    if flags.read.iter().chain(&flags.write).any(|folder| folder.starts_with('-')) {
        return Err("--automation-read-root and --automation-write-root need a folder (`./-name` for one that begins with `-`)".into());
    }
    flags.roots()
}

/// Parse the window's arguments. The root flags and `--control-token` are the suite's (they may
/// come before or after `--control`, and as `--flag=VALUE`), so one client configuration works in
/// every app of the suite.
///
/// The window takes no file, and an option the app does not have is refused, so a mistyped line opens no
/// window. No error here repeats a value: one in the wrong place may be the control token.
pub fn parse(args: &[OsString]) -> Result<Launch, String> {
    let mut typed = Vec::with_capacity(args.len());
    for (n, arg) in args.iter().enumerate() {
        match arg.to_str() {
            Some(text) => typed.push(text.to_owned()),
            None => return Err(format!("argument {} is not valid text", n + 1)),
        }
    }
    let (token, rest) = take_token_flag(typed)?;
    let (roots, rest) = RootFlags::take(&rest)?;
    let mut control = None;
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--control" => control = Some(port(it.next().ok_or("--control needs a port")?)?),
            other => match other.strip_prefix("--control=") {
                Some(inline) => control = Some(port(inline)?),
                None if is_option(other) => return Err(format!("unknown option `{}` (`localnotebook --help` lists them)", option_name(other))),
                None => return Err("the window takes only options (`localnotebook --help` lists them); a vault is opened from its File menu".into()),
            },
        }
    }
    if control.is_none() && !roots.is_empty() {
        return Err("--automation-read-root and --automation-write-root confine the control channel: start the app with `--control PORT`".into());
    }
    if control.is_none() && token.is_some() {
        return Err("--control-token is the control channel's token: start the app with `--control PORT`".into());
    }
    Ok(Launch { control, token, roots })
}

fn port(raw: &str) -> Result<u16, String> {
    raw.parse().ok().filter(|port| *port != 0).ok_or_else(|| "--control needs a port: 1 to 65535".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "a-token-the-user-chose-0123456789";

    fn args(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    #[test]
    fn control_takes_a_port() {
        assert!(parse(&args(&[])).expect("no arguments at all opens the window").control.is_none());
        assert_eq!(parse(&args(&["--control", "7979"])).expect("a control port").control, Some(7979));
        assert_eq!(parse(&args(&["--control=7980"])).expect("inline").control, Some(7980));
        for bad in ["0", "65536", "abc", "-1"] {
            assert!(parse(&args(&["--control", bad])).is_err(), "{bad}");
        }
        assert!(parse(&args(&["--control"])).is_err());
    }

    #[test]
    fn the_roots_belong_to_the_control_channel() {
        let launch = parse(&args(&["--control", "7979", "--automation-read-root", "in", "--automation-write-root=out"])).expect("roots with control");
        assert_eq!(launch.roots.read, ["in"]);
        assert_eq!(launch.roots.write, ["out"]);
        let e = parse(&args(&["--automation-read-root", "in"])).unwrap_err();
        assert!(e.contains("confine the control channel") && e.contains("--control"), "{e}");
    }

    #[test]
    fn the_control_token_belongs_to_the_control_channel() {
        let launch = parse(&args(&["--control-token", TOKEN, "--control", "7979"])).expect("a token with control");
        assert_eq!(launch.token, Some(Token::parse(TOKEN).expect("a token")));
        assert_eq!(launch.control, Some(7979));
        let inline = parse(&args(&["--control=7979", &format!("--control-token={TOKEN}")])).expect("inline");
        assert!(inline.token.is_some());
        assert!(parse(&args(&["--control", "7979"])).expect("no token").token.is_none());
        let e = parse(&args(&["--control-token", TOKEN])).unwrap_err();
        assert!(e.contains("--control PORT") && !e.contains(TOKEN), "{e}");
    }

    #[test]
    fn an_invalid_control_token_is_refused_without_repeating_it() {
        for bad in [
            &["--control", "7979", "--control-token", "short"][..],
            &["--control", "7979", "--control-token"],
            &["--control", "7979", "--control-token", "--automation-read-root", "in"],
        ] {
            let e = parse(&args(bad)).unwrap_err();
            assert!(e.contains("--control-token"), "{e}");
            assert!(!e.contains("short"), "{e}");
        }
        let twice = ["--control", "7979", "--control-token", TOKEN, "--control-token=another-token-0123456789"];
        assert!(parse(&args(&twice)).unwrap_err().contains("twice"));
    }

    /// A mistyped option opens no window, and its message has its name alone: what comes with it may be the token.
    #[test]
    fn an_unknown_option_is_refused_by_its_name_alone() {
        for (typed, name) in [
            (format!("--control-tokn={TOKEN}"), "`--control-tokn`"),
            (format!("--control-token:{TOKEN}"), "`--control-token`"),
            ("-x".into(), "`-x`"),
            ("--nope".into(), "`--nope`"),
        ] {
            for line in [vec![typed.as_str()], vec!["--control", "7979", &typed]] {
                let e = parse(&args(&line)).unwrap_err();
                assert!(e.contains("unknown option") && e.contains(name) && !e.contains(TOKEN), "{e}");
            }
        }
        // The value of `--control`, neither; nor what is no option.
        for line in [vec!["--control", TOKEN], vec!["--control=a-token-the-user-chose-0123456789"]] {
            let e = parse(&args(&line)).unwrap_err();
            assert!(e.contains("--control needs a port") && !e.contains(TOKEN), "{e}");
        }
        for line in [vec![TOKEN], vec!["--control=7979", TOKEN], vec!["-"], vec!["--control=7979", ""]] {
            let e = parse(&args(&line)).unwrap_err();
            assert!(e.contains("takes only options") && !e.contains(TOKEN), "{e}");
        }
    }

    /// A root flag with no folder takes the next option for one, and doesn't repeat the token in it.
    #[test]
    fn a_root_that_begins_with_a_dash_is_not_repeated() {
        for flag in ["--automation-read-root", "--automation-write-root"] {
            let launch = parse(&args(&["--control=7979", flag, &format!("--control-tokn={TOKEN}")])).expect("a folder, so far");
            let e = roots(&launch.roots).unwrap_err();
            assert!(e.contains(flag) && !e.contains(TOKEN), "{e}");
        }
    }

    /// An argument that is not valid text is told by its place.
    #[test]
    fn an_argument_that_is_not_text_is_told_by_its_place() {
        #[cfg(windows)]
        let odd: OsString = std::os::windows::ffi::OsStringExt::from_wide(&[0x61, 0xD800]);
        #[cfg(not(windows))]
        let odd: OsString = std::os::unix::ffi::OsStringExt::from_vec(vec![0x61, 0xFF]);
        assert_eq!(parse(&["--control=7979".into(), odd]).unwrap_err(), "argument 2 is not valid text");
    }
}
