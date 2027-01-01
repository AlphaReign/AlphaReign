//! Addresses with a name and password in them, such as `http://name:password@proxy.lan:3128`. They are kept whole and
//! shown without the password. An address that comes back as it was shown gets its password again, but only for the
//! host it was given for.

use crate::settings::HIDDEN;

/// An address whose password is hidden was sent for another host, or for none that is saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("Enter the password in the address again when changing its host or port.")]
pub struct PasswordNeeded;

/// The address in three: up to the name and password, these, and what follows their `@`.
fn parts(address: &str) -> Option<(&str, &str, &str)> {
    let start = address.find("://").map_or(0, |at| at + 3);
    // A browser takes any number of slashes here, of both kinds, and so does the web library.
    let start = start + address[start..].len() - address[start..].trim_start_matches(['/', '\\']).len();
    let end = address[start..].find(['/', '\\', '?', '#']).map_or(address.len(), |at| start + at);
    // A password with a slash in it, as somebody typed it: the address does not work, and still holds it.
    let works = url::Url::parse(address).is_ok();
    let at = if works { address[start..end].rfind('@') } else { address[start..].rfind('@') }? + start;
    Some((&address[..start], &address[start..at], &address[at + 1..]))
}

/// The address as it may be shown: the password hidden. A name without a password is hidden too, because some
/// services take their key there.
pub fn shown(address: &str) -> String {
    match parts(address) {
        Some((start, login, rest)) => match login.split_once(':') {
            Some((name, password)) if !password.is_empty() => format!("{start}{name}:{HIDDEN}@{rest}"),
            _ => format!("{start}{HIDDEN}@{rest}"),
        },
        None => address.to_string(),
    }
}

/// The address with no name and password: for a link that somebody else opens.
pub fn without_login(address: &str) -> String {
    parts(address).map_or_else(|| address.to_string(), |(start, _, rest)| format!("{start}{rest}"))
}

/// What an address stands for that came from a form: with the saved password where it is still hidden.
pub fn kept(sent: &str, saved: &str) -> Result<String, PasswordNeeded> {
    let sent = sent.trim();
    let Some((start, login, rest)) = parts(sent).filter(|(_, login, _)| login.contains(HIDDEN)) else {
        return Ok(sent.to_string());
    };
    if sent == shown(saved) {
        return Ok(saved.to_string());
    }
    let (_, saved_login, _) = parts(saved).ok_or(PasswordNeeded)?;
    if !same_place(sent, saved) {
        return Err(PasswordNeeded);
    }
    let whole = match (login.split_once(':'), saved_login.split_once(':')) {
        (Some((name, HIDDEN)), Some((_, password))) if !password.is_empty() => format!("{name}:{password}"),
        (None, None) => saved_login.to_string(),
        (None, Some((_, ""))) => saved_login.to_string(),
        _ => return Err(PasswordNeeded),
    };
    Ok(format!("{start}{whole}@{rest}"))
}

/// Whether both lead to the same program: the same scheme, host and port.
fn same_place(a: &str, b: &str) -> bool {
    let place = |text: &str| {
        let url = url::Url::parse(text).ok()?;
        Some((url.scheme().to_string(), url.host_str()?.to_lowercase(), url.port_or_known_default()))
    };
    place(a).is_some_and(|a| Some(a) == place(b))
}

/// For a field that an answer holds.
pub fn serialize<S: serde::Serializer>(address: &str, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&shown(address))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_password_is_hidden_and_the_rest_is_shown() {
        for (address, seen) in [
            ("http://sample:hush@proxy.lan:3128", "http://sample:********@proxy.lan:3128"),
            ("socks5://sample:hu:s@h@127.0.0.1:1080/", "socks5://sample:********@127.0.0.1:1080/"),
            ("https://hush@indexer.test/api?a=b@c", "https://********@indexer.test/api?a=b@c"),
            ("https://hush:@indexer.test", "https://********@indexer.test"),
            ("https://:hush@indexer.test", "https://:********@indexer.test"),
            ("http:///sample:hush@indexer.test", "http:///sample:********@indexer.test"),
            // None of these works, and each holds a password all the same.
            ("sample:hush@proxy.lan:3128", "sample:********@proxy.lan:3128"),
            ("http://sample:hu/sh@proxy.lan", "http://sample:********@proxy.lan"),
            // Nothing to hide.
            ("http://[::1]:8191/a@b", "http://[::1]:8191/a@b"),
            ("http://plex.lan:32400", "http://plex.lan:32400"),
            ("", ""),
        ] {
            assert_eq!(shown(address), seen);
            assert_eq!(kept(seen, address).as_deref(), Ok(address), "sent back as it was shown");
            assert!(!without_login(address).contains("hush"));
        }
        assert_eq!(without_login("http://sample:hush@plex.lan:32400/web"), "http://plex.lan:32400/web");
    }

    #[test]
    fn a_hidden_password_goes_to_no_other_place() {
        let saved = "http://sample:hush@proxy.lan:3128";
        for other in [
            "http://sample:********@other.lan:3128",
            "http://sample:********@proxy.lan:3129",
            "http://sample:********@proxy.lan",
            "https://sample:********@proxy.lan:3128",
            "http://sample:********@proxy.lan:3128@other.lan",
            "http://sample:********@other.lan\\@proxy.lan:3128",
            "http://********@proxy.lan:3128",
            "http://sample:x********@proxy.lan:3128",
        ] {
            assert_eq!(kept(other, saved), Err(PasswordNeeded), "{other}");
        }
        assert_eq!(kept("http://sample:********@proxy.lan:3128", ""), Err(PasswordNeeded));
        assert_eq!(kept("http://sample:********@proxy.lan:3128", "http://proxy.lan:3128"), Err(PasswordNeeded));
        // The same place: another name or path changes nothing about who gets the password.
        assert_eq!(
            kept(" http://other:********@PROXY.lan:3128/new ", saved).as_deref(),
            Ok("http://other:hush@PROXY.lan:3128/new")
        );
        // Typed anew, or taken out: as it was typed.
        for typed in ["http://sample:new@other.lan", "http://proxy.lan:3128", ""] {
            assert_eq!(kept(typed, saved).as_deref(), Ok(typed));
        }
    }
}
