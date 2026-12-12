use super::{Query, target};
use crate::error::StoreError;

/// The refusal code every rule of `target` answers.
fn refused() -> Result<(), StoreError> {
    Err(StoreError::code("url_target_invalid"))
}

/// Runs `target` and keeps only whether it passed. Inputs: the text and the query rule.
/// Output: `Ok(())` or the refusal.
fn checked(text: &str, query: Query) -> Result<(), StoreError> {
    target(text, query).map(|_| ())
}

#[test]
fn https_to_any_host_is_a_target() {
    let found = target("https://api.openai.com/v1", Query::Refused).unwrap();
    assert_eq!(found.url.as_str(), "https://api.openai.com/v1");
    assert!(!found.loopback);
}

#[test]
fn plain_http_to_a_loopback_v4_host_is_a_target() {
    let found = target("http://127.0.0.1:8080/v1", Query::Refused).unwrap();
    assert!(found.loopback);
    assert!(
        target("http://127.0.0.2:8080", Query::Refused)
            .unwrap()
            .loopback
    );
}

#[test]
fn plain_http_to_a_loopback_v6_host_is_a_target() {
    assert!(
        target("http://[::1]:11434/v1", Query::Refused)
            .unwrap()
            .loopback
    );
}

#[test]
fn plain_http_to_localhost_in_any_case_is_a_target() {
    assert!(
        target("http://localhost:8080", Query::Refused)
            .unwrap()
            .loopback
    );
    assert!(target("http://LOCALHOST", Query::Refused).unwrap().loopback);
    assert!(
        target("https://LOCALHOST/v1", Query::Refused)
            .unwrap()
            .loopback
    );
}

#[test]
fn plain_http_to_a_non_loopback_host_is_refused() {
    for text in [
        "http://api.openai.com/v1",
        "http://192.168.1.10:8080",
        "http://10.0.0.1:11434/v1",
        "http://0.0.0.0:8080/v1",
        "http://localhost.attacker.invalid/v1",
    ] {
        assert_eq!(checked(text, Query::Allowed), refused(), "{text}");
    }
}

#[test]
fn a_user_is_refused() {
    assert_eq!(
        checked("https://user@api.openai.com/v1", Query::Allowed),
        refused()
    );
    assert_eq!(
        checked("http://user@127.0.0.1/v1", Query::Allowed),
        refused()
    );
}

#[test]
fn a_password_is_refused() {
    assert_eq!(
        checked("https://:pass@api.openai.com/v1", Query::Allowed),
        refused()
    );
    assert_eq!(
        checked("https://user:pass@api.openai.com/v1", Query::Allowed),
        refused()
    );
}

#[test]
fn a_fragment_is_refused() {
    assert_eq!(
        checked("https://api.openai.com/v1#x", Query::Allowed),
        refused()
    );
    assert_eq!(
        checked("https://api.openai.com/v1#", Query::Allowed),
        refused()
    );
}

#[test]
fn another_scheme_or_no_host_is_refused() {
    for text in [
        "ftp://127.0.0.1/v1",
        "file:///etc/passwd",
        "ws://127.0.0.1/v1",
        "not a url",
        "",
    ] {
        assert_eq!(checked(text, Query::Allowed), refused(), "{text:?}");
    }
}

#[test]
fn a_query_is_refused_for_the_relay_and_allowed_for_net() {
    let text = "https://api.example.test/v1/search?q=a";
    assert_eq!(checked(text, Query::Refused), refused());
    assert_eq!(
        target(text, Query::Allowed).unwrap().url.query(),
        Some("q=a")
    );
    assert_eq!(
        checked("https://api.example.test/v1?", Query::Refused),
        refused()
    );
}

/// A lookup past the address cap pins only the first distinct addresses, in the lookup's
/// order, while every address, the dropped ones too, is still checked first.
#[test]
fn a_lookup_past_the_address_cap_pins_the_first_distinct_addresses() {
    use super::address::{ADDRESSES_MAX, pinned};
    use std::net::{IpAddr, Ipv4Addr};
    let parsed = url::Url::parse("https://many.example/x").unwrap();
    let count = u8::try_from(ADDRESSES_MAX + 4).unwrap();
    let many: Vec<IpAddr> = (1..=count)
        .flat_map(|last| [IpAddr::V4(Ipv4Addr::new(140, 82, 112, last)); 2])
        .collect();
    assert!(many.len() > ADDRESSES_MAX + 1);
    let refusal = || StoreError::code("refused");
    let pin = pinned(&parsed, 443, |_, _| Ok(many.clone()), refusal);
    let kept: Vec<String> = (1..=ADDRESSES_MAX)
        .map(|last| format!("140.82.112.{last}"))
        .collect();
    assert_eq!(
        pin,
        Ok(Some(format!("many.example:443:{}", kept.join(","))))
    );
    let mut last_refused = many;
    last_refused.push(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5)));
    assert_eq!(
        pinned(&parsed, 443, |_, _| Ok(last_refused), refusal),
        Err(refusal())
    );
}

/// Today's `pinned` body, kept as the oracle the faster one must match byte for byte: the
/// same checks, then the line built with `to_string`, `join` and `format!`. Inputs and
/// output as `pinned`.
fn formatted_pinned<E>(
    parsed: &url::Url,
    port: u16,
    resolve: impl FnOnce(&str, u16) -> Result<Vec<std::net::IpAddr>, E>,
    refused: impl Fn() -> E,
) -> Result<Option<String>, E> {
    use super::address::{ADDRESSES_MAX, address_allowed};
    use std::net::IpAddr;
    let name = match parsed.host() {
        Some(url::Host::Ipv4(address)) => {
            return address_allowed(IpAddr::V4(address))
                .then_some(None)
                .ok_or_else(&refused);
        }
        Some(url::Host::Ipv6(address)) => {
            return address_allowed(IpAddr::V6(address))
                .then_some(None)
                .ok_or_else(&refused);
        }
        Some(url::Host::Domain(name)) => name,
        None => return Err(refused()),
    };
    let resolved = resolve(name, port)?;
    if resolved.is_empty() || !resolved.iter().all(|address| address_allowed(*address)) {
        return Err(refused());
    }
    let mut kept: Vec<IpAddr> = Vec::with_capacity(ADDRESSES_MAX);
    for address in resolved {
        if kept.len() == ADDRESSES_MAX {
            break;
        }
        if !kept.contains(&address) {
            kept.push(address);
        }
    }
    assert!(!kept.is_empty() && kept.len() <= ADDRESSES_MAX);
    let addresses: Vec<String> = kept
        .iter()
        .map(|address| match address {
            IpAddr::V4(address) => address.to_string(),
            IpAddr::V6(address) => format!("[{address}]"),
        })
        .collect();
    Ok(Some(format!("{name}:{port}:{}", addresses.join(","))))
}

/// Runs `pinned` and the oracle on one URL, port and lookup and asserts both give the same
/// line, `None`, refusal or lookup error. Inputs: the URL text, the port and the lookup.
/// Output: the shared answer.
fn same_as_formatted(
    url: &str,
    port: u16,
    lookup: Result<Vec<std::net::IpAddr>, StoreError>,
) -> Result<Option<String>, StoreError> {
    use super::address::pinned;
    let parsed = url::Url::parse(url).unwrap();
    let refusal = || StoreError::code("net_address_refused");
    let asked = |name: &str, asked_port: u16| {
        assert_eq!((name, asked_port), ("api.example.com", port));
        lookup.clone()
    };
    let fast = pinned(&parsed, port, asked, refusal);
    let oracle = formatted_pinned(&parsed, port, |_, _| lookup.clone(), refusal);
    assert_eq!(fast, oracle, "url {url} port {port} lookup {lookup:?}");
    fast
}

/// Parses a list of address texts. Input: the texts. Output: the addresses.
fn addresses(texts: &[&str]) -> Vec<std::net::IpAddr> {
    texts.iter().map(|text| text.parse().unwrap()).collect()
}

const HOST: &str = "https://api.example.com/v1";

/// Every value of one octet, in each of the four places, writes the same line as the
/// formatted oracle; each case is checked to be an allowed address so none is refused by
/// accident. The first place skips the values `address_allowed` refuses.
#[test]
fn pinned_writes_every_octet_value_in_every_place_as_formatted() {
    use super::address::address_allowed;
    use std::net::{IpAddr, Ipv4Addr};
    let mut first_place_widths = [false; 3];
    for place in 0..4 {
        for value in 0..=255u8 {
            let mut octets = [8, 8, 8, 8];
            octets[place] = value;
            let address = IpAddr::V4(Ipv4Addr::from(octets));
            if place == 0 && !address_allowed(address) {
                continue;
            }
            assert!(address_allowed(address), "{address}");
            if place == 0 {
                first_place_widths[value.to_string().len() - 1] = true;
            }
            let line = same_as_formatted(HOST, 443, Ok(vec![address]));
            assert_eq!(line, Ok(Some(format!("api.example.com:443:{address}"))));
        }
    }
    assert_eq!(first_place_widths, [true; 3]);
}

/// Octets of mixed widths, ports of every width from 0 to 65535, and several addresses in
/// one lookup write the same line as the formatted oracle.
#[test]
fn pinned_writes_mixed_widths_and_every_port_width_as_formatted() {
    let mixed = addresses(&["1.22.133.4", "8.0.10.99", "99.100.255.0", "9.99.0.255"]);
    for port in [0, 1, 9, 10, 99, 100, 443, 9999, 10000, 65535] {
        let line = same_as_formatted(HOST, port, Ok(mixed.clone()));
        assert_eq!(
            line,
            Ok(Some(format!(
                "api.example.com:{port}:1.22.133.4,8.0.10.99,99.100.255.0,9.99.0.255"
            )))
        );
    }
}

/// IPv6 addresses, written compressed or in full, and a lookup mixing IPv4 and IPv6, write
/// the same bracketed line as the formatted oracle.
#[test]
fn pinned_writes_ipv6_and_mixed_lookups_as_formatted() {
    let full = "2606:4700:4700:1111:1111:1111:1111:1111";
    for (texts, written) in [
        (
            vec!["2606:50c0:8000::154"],
            "[2606:50c0:8000::154]".to_owned(),
        ),
        (vec![full], format!("[{full}]")),
        (
            vec!["2606:50c0:8000::154", "140.82.112.4", full],
            format!("[2606:50c0:8000::154],140.82.112.4,[{full}]"),
        ),
    ] {
        let line = same_as_formatted(HOST, 443, Ok(addresses(&texts)));
        assert_eq!(line, Ok(Some(format!("api.example.com:443:{written}"))));
    }
}

/// Duplicates next to each other or apart are dropped, keeping each address's first place
/// in the lookup, as the formatted oracle does.
#[test]
fn pinned_dedupes_in_lookup_order_as_formatted() {
    let line = same_as_formatted(
        HOST,
        443,
        Ok(addresses(&[
            "140.82.112.4",
            "140.82.112.4",
            "140.82.112.3",
            "8.8.8.8",
            "140.82.112.3",
            "140.82.112.4",
        ])),
    );
    assert_eq!(
        line,
        Ok(Some(
            "api.example.com:443:140.82.112.4,140.82.112.3,8.8.8.8".to_owned()
        ))
    );
}

/// A lookup past the cap keeps the first `ADDRESSES_MAX` distinct addresses, and a duplicate
/// among the first ones lets the next distinct address in, as the formatted oracle does.
#[test]
fn pinned_caps_distinct_addresses_as_formatted() {
    use super::address::ADDRESSES_MAX;
    use std::net::{IpAddr, Ipv4Addr};
    let distinct: Vec<IpAddr> = (1..=23u8)
        .map(|last| IpAddr::V4(Ipv4Addr::new(140, 82, 112, last)))
        .collect();
    let line = same_as_formatted(HOST, 443, Ok(distinct.clone()))
        .unwrap()
        .unwrap();
    assert_eq!(line.matches(',').count() + 1, ADDRESSES_MAX);
    assert!(line.ends_with(",140.82.112.16"));
    let mut doubled = distinct;
    doubled.insert(1, doubled[0]);
    let line = same_as_formatted(HOST, 443, Ok(doubled)).unwrap().unwrap();
    assert_eq!(line.matches(',').count() + 1, ADDRESSES_MAX);
    assert!(line.ends_with(",140.82.112.16"));
}

/// An empty lookup, one refused address first or last, a lookup error, IP literal hosts
/// allowed or refused, and a URL with no host answer as the formatted oracle does.
#[test]
fn pinned_refuses_and_passes_through_as_formatted() {
    let refusal = Err(StoreError::code("net_address_refused"));
    assert_eq!(same_as_formatted(HOST, 443, Ok(vec![])), refusal);
    for texts in [
        ["10.0.0.1", "140.82.112.4"],
        ["140.82.112.4", "10.0.0.1"],
        ["fe80::1", "140.82.112.4"],
        ["140.82.112.4", "fe80::1"],
    ] {
        assert_eq!(same_as_formatted(HOST, 443, Ok(addresses(&texts))), refusal);
    }
    let failed = StoreError::code("lookup_failed");
    assert_eq!(
        same_as_formatted(HOST, 443, Err(failed.clone())),
        Err(failed)
    );
    for (url, answer) in [
        ("https://8.8.8.8/v1", Ok(None)),
        ("https://[2606:50c0:8000::154]/v1", Ok(None)),
        ("https://10.0.0.1/v1", refusal.clone()),
        ("https://[fe80::1]/v1", refusal.clone()),
        ("data:text/plain,x", refusal.clone()),
    ] {
        assert_eq!(same_as_formatted(url, 443, Ok(vec![])), answer, "{url}");
    }
}
