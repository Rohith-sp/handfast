//! What the agent may do with web pages.

use crate::{
    Act, Action, Assessment, Element, Level, Risk,
    desktop::{control, told_risks},
};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use url::{Host, Url};

/// An address can carry data out. Longer ones than this ask in Auto mode.
const LONGEST_QUIET_ADDRESS: usize = 300;
/// Links with more words are mostly headlines, where words such as "post" and
/// "order" say nothing about what the link does.
const LONGEST_COMMAND: usize = 3;

/// Endings of names that belong to the local network.
const LOCAL_NAMES: &[&str] = &["localhost", "local", "internal", "lan", "home.arpa"];

/// Parts of a field's type, autocomplete and names that mark a secret.
const SECRET_FIELDS: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "passcode",
    "passphrase",
    "otp",
    "totp",
    "2fa",
    "mfa",
    "one-time-code",
    "pin",
];
const CARD_FIELDS: &[&str] = &[
    "cardnumber",
    "ccnumber",
    "creditcard",
    "cvc",
    "cvv",
    "csc",
    "iban",
    "cardnum",
];

/// Whether the address leads to this computer or the local network. A public
/// name that points there is not recognized.
pub fn is_local_address(address: &str) -> bool {
    Url::parse(address).is_ok_and(|url| is_local(&url))
}

fn is_local(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => is_local_ip(IpAddr::V4(ip)),
        Some(Host::Ipv6(ip)) => is_local_ip(IpAddr::V6(ip)),
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.').to_lowercase();
            !name.contains('.')
                || LOCAL_NAMES.iter().any(|local| {
                    name.strip_suffix(local)
                        .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
                })
        }
        None => false,
    }
}

fn is_local_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [first, second, ..] = ip.octets();
            first == 0
                || ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.is_broadcast()
                || ip.is_multicast()
                // Shared by providers, and used by private networks.
                || (first == 100 && (64..128).contains(&second))
        }
        IpAddr::V6(ip) => {
            let first = ip.segments()[0];
            ip == Ipv6Addr::UNSPECIFIED
                || ip.is_loopback()
                || first & 0xfe00 == 0xfc00
                || first & 0xffc0 == 0xfe80
                || first & 0xff00 == 0xff00
                || embedded(ip).is_some_and(|ip| is_local_ip(IpAddr::V4(ip)))
        }
    }
}

/// The IPv4 address inside an IPv6 one.
fn embedded(ip: Ipv6Addr) -> Option<Ipv4Addr> {
    let [.., high, low] = ip.segments();
    let translated = ip.segments()[..6] == [0x64, 0xff9b, 0, 0, 0, 0];
    ip.to_ipv4_mapped()
        .or_else(|| translated.then(|| Ipv4Addr::from((u32::from(high) << 16) | u32::from(low))))
}

/// `None` if this is not an action in the browser.
pub fn assess(action: &Action) -> Option<Assessment> {
    Some(match action {
        Action::OpenPage(address) => open(address),
        Action::ReadPage(_) => Assessment::new(Level::Read),
        Action::GoBack(_) => Assessment::new(Level::Low),
        Action::UsePage { element, act } => using(element, act),
        _ => return None,
    })
}

fn open(address: &str) -> Assessment {
    let Ok(url) = Url::parse(address) else {
        return Assessment::blocked("this is not a full web address".into());
    };
    // `file:` would get around the rules for files, and others start apps.
    if !matches!(url.scheme(), "http" | "https") {
        return Assessment::blocked("only http and https addresses can be opened".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Assessment::blocked("the address has a user name or password in it".into());
    }
    let level = if address.len() > LONGEST_QUIET_ADDRESS {
        Level::Other
    } else {
        Level::Low
    };
    let found = Assessment::new(level);
    if is_local(&url) {
        // Routers and programs on this computer often trust everyone there.
        return found.with([Risk::Security]);
    }
    found
}

fn using(element: &Element, act: &Act) -> Assessment {
    let field = element.field.to_lowercase();
    let parts: Vec<&str> = field
        .split(|c: char| !c.is_alphanumeric() && c != '-')
        .collect();
    let has = |names: &[&str]| {
        // As in `card-number` and `card_number`.
        let joined = field.replace(['-', '_'], "");
        names.iter().any(|name| {
            // Short names are part of many other words.
            if name.len() > 4 {
                field.contains(name) || joined.contains(name)
            } else {
                parts
                    .iter()
                    .any(|part| part.split('-').any(|one| one == *name))
            }
        })
    };
    if parts.first() == Some(&"file") {
        return Assessment::blocked("handfast does not upload files".into());
    }
    let card = has(CARD_FIELDS) || parts.iter().any(|part| part.starts_with("cc-"));
    let money = card.then_some(Risk::Payment);
    match act {
        Act::Type { .. } | Act::Choose(_) if has(SECRET_FIELDS) => {
            Assessment::blocked("handfast does not fill in passwords and codes".into())
        }
        Act::Type { .. } => Assessment::new(Level::Other).with(money),
        Act::Choose(option) => Assessment::new(Level::Other)
            .with(told_risks(option))
            .with(money),
        // This can send the whole form.
        Act::Enter => click(element).with([Risk::Unclear]).with(money),
        Act::Click => click(element),
    }
}

fn click(element: &Element) -> Assessment {
    let Some(link) = &element.link else {
        return control(&element.name, "click");
    };
    if element.role == "button" {
        return open(link).and(control(&element.name, "click"));
    }
    // What is shown and what screen readers get are separate parts.
    let risks = element.name.split(" / ").flat_map(|part| {
        let short = part.split_whitespace().count() <= LONGEST_COMMAND;
        // As in "Delete my account permanently".
        let first = part.split_whitespace().next().unwrap_or("");
        told_risks(if short { part } else { first })
    });
    // That one is for words such as "Next", here for the next page.
    open(link).with(risks.filter(|risk| *risk != Risk::Unclear))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn element(name: &str, field: &str, link: Option<&str>) -> Element {
        Element {
            page: "https://example.com/".into(),
            role: if link.is_some() { "link" } else { "button" }.into(),
            name: name.into(),
            field: field.into(),
            link: link.map(Into::into),
        }
    }

    fn typed(field: &str) -> Assessment {
        using(&element("x", field, None), &Act::Type { characters: 3 })
    }

    fn clicked(name: &str, link: Option<&str>) -> Assessment {
        using(&element(name, "", link), &Act::Click)
    }

    #[test]
    fn only_web_pages_are_opened() {
        for address in [
            "file:///etc/passwd",
            "chrome://settings",
            "view-source:https://example.com",
            "javascript:alert(1)",
            "data:text/html,x",
            "mailto:a@b.c",
            "https://user:secret@example.com",
            "example.com",
        ] {
            assert!(open(address).blocked.is_some(), "{address}");
            assert!(clicked("x", Some(address)).blocked.is_some(), "{address}");
        }
        assert_eq!(
            open("https://example.com/a?b=c"),
            Assessment::new(Level::Low)
        );
        let long = format!("https://example.com/?q={}", "x".repeat(300));
        assert_eq!(open(&long).level, Level::Other);
    }

    #[test]
    fn local_addresses_ask() {
        for address in [
            "http://localhost:3000",
            "http://app.localhost",
            "http://LOCALHOST./",
            "http://127.1/",
            "http://2130706433/",
            "http://0/",
            "http://192.168.1.1",
            "http://169.254.169.254/latest",
            "http://100.100.1.1",
            "http://[::1]/",
            "http://[::ffff:10.0.0.1]/",
            "http://[64:ff9b::7f00:1]/",
            "http://[fd00::1]/",
            "http://router/",
            "http://printer.local/",
            "http://nas.home.arpa/",
        ] {
            assert!(is_local_address(address), "{address}");
            assert!(open(address).risks.contains(&Risk::Security), "{address}");
        }
        for address in [
            "https://example.com",
            "https://notlocal.com",
            "https://mylocalhost.org",
            "http://8.8.8.8",
            "https://[2606:4700::1111]/",
        ] {
            assert!(!is_local_address(address), "{address}");
        }
    }

    #[test]
    fn links_are_quieter_than_buttons() {
        let link = Some("https://example.com/2");
        assert_eq!(clicked("Next", link), Assessment::new(Level::Low));
        assert_eq!(
            clicked("How to order a blog post online", link),
            Assessment::new(Level::Low)
        );
        assert!(
            clicked("Delete account", link)
                .risks
                .contains(&Risk::Deletion)
        );
        for name in [
            "Delete item / Delete",
            "Remove blue shirt from cart / Remove",
            "Delete my account permanently",
            "Everything about our blue shirts / Buy now",
        ] {
            assert!(!clicked(name, link).risks.is_empty(), "{name}");
        }
        let mut button = element("Continue", "", link);
        button.role = "button".into();
        assert!(using(&button, &Act::Click).risks.contains(&Risk::Unclear));
        let mail = element("Mail", "", Some("mailto:a@b.c"));
        assert!(using(&mail, &Act::Enter).blocked.is_some());
        assert_eq!(clicked("Show more", None), Assessment::new(Level::Other));
        assert!(clicked("Buy now", None).risks.contains(&Risk::Payment));
        assert!(clicked("", None).risks.contains(&Risk::Unclear));
    }

    #[test]
    fn secrets_are_not_filled_in() {
        for field in [
            "password",
            "text current-password",
            "text one-time-code code",
            "text user_password",
            "tel otp",
            "text login-otp",
        ] {
            assert!(typed(field).blocked.is_some(), "{field}");
        }
        for field in [
            "text cc-number",
            "text card-number",
            "tel card_number",
            "text cvc",
        ] {
            assert!(typed(field).risks.contains(&Risk::Payment), "{field}");
        }
        for field in ["text shipping", "search q", "email email", "text option"] {
            assert_eq!(typed(field), Assessment::new(Level::Other), "{field}");
        }
        assert!(clicked("Choose", None).blocked.is_none());
        let file = element("Photo", "file photo", None);
        assert!(using(&file, &Act::Click).blocked.is_some());
        let enter = using(&element("Search", "search q", None), &Act::Enter);
        assert!(enter.risks.contains(&Risk::Unclear));
    }
}
