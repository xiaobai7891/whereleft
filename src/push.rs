//! Messages to the user's phone through a Telegram bot, sent by the curl that comes with Windows.

use std::io::{self, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use crate::config::{Proxy, Reminders};
use crate::win::{proxy, secret};

const API: &str = "https://api.telegram.org";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushError {
    /// Token or chat are missing, or were saved by somebody else.
    NotSet,
    NoCurl,
    Network,
    Proxy,
    BadToken,
    /// The bot may not write there, for example because it was never written to.
    BadChat,
    /// Any other answer, with its number.
    Refused(u16),
}

impl PushError {
    /// It may work a little later without the user doing anything.
    pub fn may_pass(self) -> bool {
        matches!(self, Self::Network | Self::Proxy | Self::Refused(429 | 500..))
    }
}

/// Who sends to whom, and by which way.
pub struct Account {
    token: String,
    chat: String,
    /// An address that curl understands.
    proxy: Option<String>,
}

impl Account {
    pub fn from(settings: &Reminders) -> Result<Self, PushError> {
        let token = secret::reveal(&settings.push_token).filter(|token| is_token(token));
        let (Some(token), true) = (token, is_chat(&settings.push_chat)) else {
            return Err(PushError::NotSet);
        };
        let proxy = match &settings.push_proxy {
            Proxy::System => proxy::system().and_then(|servers| for_https(&servers)),
            Proxy::None => None,
            Proxy::Custom(stored) => {
                let address = secret::reveal(stored).and_then(|address| proxy_address(&address));
                Some(address.ok_or(PushError::Proxy)?)
            }
        };
        Ok(Self { token, chat: settings.push_chat.clone(), proxy })
    }
}

/// Like `123456:AbC-dEf`.
pub fn is_token(text: &str) -> bool {
    text.split_once(':').is_some_and(|(id, key)| {
        let is_plain = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
        !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_digit())
            && !key.is_empty()
            && key.bytes().all(is_plain)
    })
}

/// The number of a person or, with a minus, of a group; or the public name of a channel.
pub fn is_chat(text: &str) -> bool {
    let is_name =
        |name: &str| !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    text.parse::<i64>().is_ok_and(|id| id != 0) || text.strip_prefix('@').is_some_and(is_name)
}

/// What curl makes of an address typed in by the user. Names are looked up by the proxy, because the answers
/// one gets here may be wrong ones.
pub fn proxy_address(text: &str) -> Option<String> {
    let text = text.trim();
    let (scheme, rest) = text.split_once("://").unwrap_or(("http", text));
    let scheme = match scheme.to_ascii_lowercase().as_str() {
        "http" => "http",
        "https" => "https",
        "socks4" | "socks4a" => "socks4a",
        "socks" | "socks5" | "socks5h" => "socks5h",
        _ => return None,
    };
    let rest = rest.trim_end_matches('/');
    let (host, port) = rest.rsplit_once('@').map_or(rest, |(_, server)| server).rsplit_once(':')?;
    let is_valid = !host.is_empty()
        && port.parse::<u16>().is_ok_and(|port| port != 0)
        && !rest.contains(|c: char| c.is_control() || c.is_whitespace() || c == '/');
    is_valid.then(|| format!("{scheme}://{rest}"))
}

/// Windows has one server for everything, or a list like `http=a:1;https=b:2;socks=c:3`.
fn for_https(servers: &str) -> Option<String> {
    if !servers.contains('=') {
        return proxy_address(servers);
    }
    let of = |kind: &str| {
        let mut entries = servers.split(';').filter_map(|entry| entry.trim().split_once('='));
        entries.find(|(name, _)| name.eq_ignore_ascii_case(kind)).map(|(_, server)| server.to_string())
    };
    let socks = || of("socks").map(|server| format!("socks5://{server}"));
    proxy_address(&of("https").or_else(|| of("http")).or_else(socks)?)
}

/// Waits for the answer, for up to 20 seconds.
pub fn send(account: &Account, text: &str) -> Result<(), PushError> {
    // on the command line the token would be visible to every other program
    let (code, status) = run_curl(&options(API, account, text)).map_err(|_| PushError::NoCurl)?;
    judge(code, status, account.proxy.is_some())
}

/// Options for curl in the form of a file.
fn options(api: &str, account: &Account, text: &str) -> String {
    let mut lines = vec![
        ("url", format!("{api}/bot{}/sendMessage", account.token)),
        ("data-urlencode", format!("chat_id={}", account.chat)),
        ("data-urlencode", format!("text={text}")),
        ("connect-timeout", "10".into()),
        ("max-time", "20".into()),
        ("output", "NUL".into()),
        ("write-out", "%{http_code}".into()),
    ];
    lines.push(match &account.proxy {
        Some(proxy) => ("proxy", proxy.clone()),
        None => ("noproxy", "*".into()),
    });
    let line = |(name, value): (&str, String)| format!("{name} = \"{}\"\n", escaped(&value));
    // Windows asks for revoked certificates without using the proxy, and may not get an answer
    lines.into_iter().map(line).chain(["ssl-revoke-best-effort\n".to_string()]).collect()
}

fn escaped(value: &str) -> String {
    let mut text = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => text.push_str(r"\\"),
            '"' => text.push_str(r#"\""#),
            '\n' => text.push_str(r"\n"),
            c if c.is_control() => text.push(' '),
            c => text.push(c),
        }
    }
    text
}

/// Returns the exit code of curl and the status of the answer, which is 0 when there was none.
fn run_curl(options: &str) -> io::Result<(i32, u16)> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let system = std::env::var_os("SystemRoot").map_or_else(|| r"C:\Windows".into(), PathBuf::from);
    let mut command = Command::new(system.join(r"System32\curl.exe"));
    for name in ["http_proxy", "https_proxy", "all_proxy", "no_proxy", "CURL_HOME"] {
        // only the settings of this program count
        command.env_remove(name);
    }
    let mut curl = command
        // not the user's own options either
        .args(["--disable", "--silent", "--config", "-"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut input) = curl.stdin.take() {
        // it may have ended already, and then its exit code says why
        let _ = input.write_all(options.as_bytes());
    }
    let output = curl.wait_with_output()?;
    let status = String::from_utf8_lossy(&output.stdout).trim().parse().unwrap_or(0);
    Ok((output.status.code().unwrap_or(-1), status))
}

fn judge(code: i32, status: u16, by_proxy: bool) -> Result<(), PushError> {
    match (code, status) {
        // cannot find, reach or talk to the proxy, or it cannot reach the server
        (5 | 7 | 56 | 97, _) if by_proxy => Err(PushError::Proxy),
        (0, 200) => Ok(()),
        (0, 0) => Err(PushError::Network),
        (0, 401 | 404) => Err(PushError::BadToken),
        (0, 400 | 403) => Err(PushError::BadChat),
        (0, status) => Err(PushError::Refused(status)),
        _ => Err(PushError::Network),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(proxy: Option<&str>) -> Account {
        Account { token: "123:AbC-d_9".into(), chat: "-42".into(), proxy: proxy.map(str::to_string) }
    }

    #[test]
    fn the_message_reaches_curl_as_it_is() {
        let text = "待授权：订单系统\n\"C:\\a\" 100% {x} [1]\u{7}";
        let expected = [
            r#"url = "https://api.telegram.org/bot123:AbC-d_9/sendMessage""#,
            r#"data-urlencode = "chat_id=-42""#,
            r#"data-urlencode = "text=待授权：订单系统\n\"C:\\a\" 100% {x} [1] ""#,
            r#"connect-timeout = "10""#,
            r#"max-time = "20""#,
            r#"output = "NUL""#,
            r#"write-out = "%{http_code}""#,
            r#"noproxy = "*""#,
            "ssl-revoke-best-effort",
        ];
        let lines = options(API, &account(None), text);
        assert_eq!(lines.lines().collect::<Vec<_>>(), expected);
        let lines = options(API, &account(Some("socks5h://127.0.0.1:7890")), "x");
        assert!(lines.contains("\nproxy = \"socks5h://127.0.0.1:7890\"\n") && !lines.contains("noproxy"));
    }

    #[test]
    fn tokens_and_chats_are_checked_before_they_are_used() {
        for good in ["123456:AbC-dEf_9", "1:a"] {
            assert!(is_token(good), "{good}");
        }
        for bad in ["", "123456", ":abc", "12:", "bot12:abc", "12:a b", "12:a\"\nurl = \"x", "12:a/../x"] {
            assert!(!is_token(bad), "{bad}");
        }
        for good in ["123456789", "-1001234567890", "@my_channel"] {
            assert!(is_chat(good), "{good}");
        }
        for bad in ["", "0", "@", "me", "12 3", "@a\"b", "1.5"] {
            assert!(!is_chat(bad), "{bad}");
        }
    }

    #[test]
    fn proxies_can_be_typed_in_the_usual_ways() {
        let address = |text: &str| proxy_address(text).unwrap_or_default();
        assert_eq!(address("127.0.0.1:7890"), "http://127.0.0.1:7890");
        assert_eq!(address(" socks5://127.0.0.1:7890/ "), "socks5h://127.0.0.1:7890");
        assert_eq!(
            address("SOCKS5H://user:p@ss@proxy.example:1080"),
            "socks5h://user:p@ss@proxy.example:1080"
        );
        assert_eq!(address("http://[::1]:8080"), "http://[::1]:8080");
        for bad in
            ["", "127.0.0.1", "host:0", "host:99999", ":80", "ftp://a:1", "a b:80", "http://a/b:80", "a:1\nb"]
        {
            assert_eq!(proxy_address(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_proxy_of_windows_can_be_a_list() {
        let found = |servers: &str| for_https(servers).unwrap_or_default();
        assert_eq!(found("127.0.0.1:7890"), "http://127.0.0.1:7890");
        assert_eq!(found("http=a:1;https=b:2;socks=c:3"), "http://b:2");
        assert_eq!(found("ftp=x:9; HTTP=a:1"), "http://a:1");
        assert_eq!(found("socks=c:3"), "socks5h://c:3");
        assert_eq!((for_https("ftp=x:9"), for_https("")), (None, None));
    }

    #[test]
    fn every_outcome_has_a_reason() {
        assert_eq!(judge(0, 200, true), Ok(()));
        for (code, status, by_proxy, reason) in [
            (0, 401, false, PushError::BadToken),
            (0, 404, false, PushError::BadToken),
            (0, 400, false, PushError::BadChat),
            (0, 403, true, PushError::BadChat),
            (0, 502, false, PushError::Refused(502)),
            (7, 0, true, PushError::Proxy),
            (7, 0, false, PushError::Network),
            (28, 0, true, PushError::Network),
            // the answer broke off
            (18, 200, false, PushError::Network),
            (0, 0, false, PushError::Network),
            (-1, 0, false, PushError::Network),
        ] {
            assert_eq!(judge(code, status, by_proxy), Err(reason), "{code} {status}");
        }
        let passing =
            [PushError::Network, PushError::Proxy, PushError::Refused(429), PushError::Refused(502)];
        assert!(passing.into_iter().all(PushError::may_pass));
        let lasting = [PushError::NotSet, PushError::NoCurl, PushError::BadToken, PushError::BadChat];
        assert!(!lasting.into_iter().chain([PushError::Refused(302)]).any(PushError::may_pass));
    }

    #[test]
    fn nothing_is_sent_without_a_token_and_a_chat() {
        let protect = |text: &str| secret::protect(text).unwrap();
        let settings = |token: String, chat: &str, push_proxy: Proxy| Reminders {
            push_token: token,
            push_chat: chat.into(),
            push_proxy,
            ..Reminders::default()
        };
        let problem = |settings: Reminders| Account::from(&settings).err();
        assert_eq!(problem(Reminders::default()), Some(PushError::NotSet));
        assert_eq!(problem(settings(protect("1:a"), "", Proxy::None)), Some(PushError::NotSet));
        // not something that this user has saved on this computer
        assert_eq!(problem(settings("1:a".into(), "5", Proxy::None)), Some(PushError::NotSet));
        let custom = Proxy::Custom("127.0.0.1:1".into());
        assert_eq!(problem(settings(protect("1:a"), "5", custom)), Some(PushError::Proxy));

        let custom = Proxy::Custom(protect("socks5://u:p@127.0.0.1:1"));
        let account = Account::from(&settings(protect("1:a"), "5", custom)).unwrap_or_else(|_| panic!());
        assert_eq!((account.token.as_str(), account.chat.as_str()), ("1:a", "5"));
        assert_eq!(account.proxy.as_deref(), Some("socks5h://u:p@127.0.0.1:1"));
    }

    #[test]
    fn a_proxy_that_is_not_there_is_named_as_the_reason() {
        // nobody listens on this port, so nothing leaves the computer
        let outcome = send(&account(Some("http://127.0.0.1:9")), "x");
        assert_eq!(outcome, Err(PushError::Proxy));
    }
}
