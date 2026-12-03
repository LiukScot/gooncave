//! Which addresses a site may point at: public IPs only, unless local sites are allowed.

use super::*;

pub(super) fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
        || a == 0
        || a >= 240
        || (a == 100 && (64..=127).contains(&b))
        || (a == 198 && (b == 18 || b == 19))
        || (a == 192 && b == 0))
}
pub(super) fn public_v6(ip: Ipv6Addr) -> bool {
    if let Some(ip) = ip.to_ipv4_mapped() {
        return public_v4(ip);
    }
    let s = ip.segments();
    // Only global unicast; exclude documentation and transition mechanisms embedding IPv4 targets.
    (s[0] & 0xe000) == 0x2000
        && s[0] != 0x2002
        && !(s[0] == 0x2001 && (s[1] < 0x200 || s[1] == 0xdb8))
}
/// The variable that lets this run reach booru sites on this computer. Only the end-to-end tests
/// set it, to talk to a fake booru; otherwise a sync record could point a site at the device.
pub const LOCAL_SITES: &str = "GOONCAVE_TEST_LOCAL_SITES";

/// Whether [`LOCAL_SITES`] is `1` for this run.
pub fn local_sites_allowed() -> bool {
    static ALLOWED: OnceLock<bool> = OnceLock::new();
    *ALLOWED.get_or_init(|| std::env::var_os(LOCAL_SITES).is_some_and(|value| value == "1"))
}

/// Sites on this computer are allowed for a whole process, so `test` runs itself again in one
/// that allows them. Returns whether this is that process.
#[cfg(test)]
pub(crate) fn allows_local_sites(test: &str) -> bool {
    if local_sites_allowed() {
        return true;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([test, "--exact", "--nocapture"])
        .env(LOCAL_SITES, "1")
        .output()
        .unwrap();
    let printed = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && printed.contains("1 passed"),
        "{printed}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    false
}

pub(crate) fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => public_v4(ip),
        IpAddr::V6(ip) => public_v6(ip),
    }
}
/// Whether two addresses share scheme, host and port, so a saved secret may go to both.
pub(crate) fn same_origin(a: &str, b: &str) -> bool {
    matches!((Url::parse(a), Url::parse(b)), (Ok(a), Ok(b)) if a.origin() == b.origin())
}
pub(crate) fn url(raw: &str) -> Result<Url> {
    let url = Url::parse(raw)
        .map_err(|_| Error::Invalid("Enter a complete HTTP or HTTPS site address.".into()))?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.host_str().is_none()
        || url.fragment().is_some()
    {
        return Err(Error::Invalid(
            "Use an HTTP or HTTPS address without a password or fragment.".into(),
        ));
    }
    let host = url
        .host_str()
        .unwrap()
        .trim_matches(['[', ']'])
        .to_ascii_lowercase();
    if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host
            .parse::<IpAddr>()
            .is_ok_and(|ip| !(public_ip(ip) || ip.is_loopback() && local_sites_allowed()))
    {
        return Err(Error::Invalid(
            "Choose a public booru address. Local and private addresses cannot be used.".into(),
        ));
    }
    Ok(url)
}
