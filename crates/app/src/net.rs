//! Every request the app makes to another computer goes through here.
//!
//! What matters is the address a name leads to, not the name: on many home networks a public
//! looking name leads to a private address. The address is checked at the moment of connecting, so
//! it can't change between the check and the connection.

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{Arc, RwLock},
    time::Duration,
};
use url::{Host, Url};

/// Whose word an address is taken on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Trust {
    /// Entered by an administrator: may lead into the private network.
    Admin,
    /// Entered by anyone else: public addresses only, unless an administrator approved the name.
    Person,
}

/// What the settings say about names. Shared with the resolver, which outlives any one change.
#[derive(Default, Clone)]
pub struct Names {
    /// People who aren't administrators may not enter names under these.
    pub protected: Vec<String>,
    /// Private names an administrator has approved for everybody.
    pub approved: Vec<String>,
}

pub struct Net {
    admin: reqwest::Client,
    person: reqwest::Client,
    pub names: Arc<RwLock<Names>>,
}

struct Guard {
    trust: Trust,
    names: Arc<RwLock<Names>>,
}

fn v4(ip: IpAddr) -> Option<Ipv4Addr> {
    match ip {
        IpAddr::V4(a) => Some(a),
        // The ways an older address can be written inside a newer one.
        IpAddr::V6(a) => a.to_ipv4_mapped().or_else(|| {
            let s = a.segments();
            let last = Ipv4Addr::from(((s[6] as u32) << 16) | s[7] as u32);
            match s {
                [0x64, 0xff9b, 0, 0, 0, 0, _, _] => Some(last),
                [0, 0, 0, 0, 0, 0, _, _] if s[6] != 0 => Some(last),
                [0x2002, a, b, ..] => Some(Ipv4Addr::from(((a as u32) << 16) | b as u32)),
                _ => None,
            }
        }),
    }
}

/// This computer itself, and the addresses cloud providers hand out credentials on.
fn never(ip: IpAddr) -> bool {
    match (v4(ip), ip) {
        (Some(a), _) => {
            a.is_loopback() || a.is_unspecified() || a.is_link_local() || a.is_multicast() || a.is_broadcast() || a.octets()[0] == 0
        }
        (None, IpAddr::V6(a)) => {
            let s = a.segments();
            // The last is Amazon's credential address, which looks like any private one.
            a.is_loopback()
                || a.is_unspecified()
                || a.is_multicast()
                || (s[0] & 0xffc0) == 0xfe80
                || a == Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254)
        }
        _ => true,
    }
}

fn private(ip: IpAddr) -> bool {
    match (v4(ip), ip) {
        (Some(a), _) => {
            let [x, y, ..] = a.octets();
            // 100.64.0.0/10 is used by Tailscale, 198.18.0.0/15 for testing, and 240 and up not at all.
            a.is_private()
                || (x == 100 && (64..128).contains(&y))
                || (x == 198 && (18..20).contains(&y))
                || (x == 192 && y == 0)
                || x >= 240
        }
        (None, IpAddr::V6(a)) => {
            let s = a.segments();
            // The last two stand for older addresses too: 64:ff9b:1::/48 for whatever a network
            // decides, and 2001::/32 for a tunnel nobody uses any more.
            (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfec0
                || (s[0] == 0x2001 && s[1] == 0xdb8)
                || s[..3] == [0x64, 0xff9b, 1]
                || s[..2] == [0x2001, 0]
        }
        _ => true,
    }
}

/// Reads an answer to its end, or gives up once it is longer than `most` bytes.
pub async fn read(mut r: reqwest::Response, most: usize) -> Result<Vec<u8>, String> {
    let mut body = vec![];
    while let Some(part) = r.chunk().await.map_err(|e| e.without_url().to_string())? {
        body.extend_from_slice(&part);
        if body.len() > most {
            return Err(format!("the answer is longer than {most} bytes"));
        }
    }
    Ok(body)
}

/// Whether `name` is `domain` or inside it.
fn under(name: &str, domain: &str) -> bool {
    let name = name.trim_end_matches('.').to_lowercase();
    let domain = domain.trim_matches('.').to_lowercase();
    !domain.is_empty() && (name == domain || name.strip_suffix(&domain).is_some_and(|rest| rest.ends_with('.')))
}

impl Names {
    fn approved(&self, name: &str) -> bool {
        self.approved.iter().any(|a| a.trim_end_matches('.').eq_ignore_ascii_case(name.trim_end_matches('.')))
    }

    fn protected(&self, name: &str) -> bool {
        self.protected.iter().any(|d| under(name, d))
    }
}

fn allowed(trust: Trust, approved: bool, ip: IpAddr) -> bool {
    !never(ip) && (trust == Trust::Admin || approved || !private(ip))
}

impl Resolve for Guard {
    fn resolve(&self, name: Name) -> Resolving {
        let (trust, names) = (self.trust, self.names.clone());
        Box::pin(async move {
            let host = name.as_str().to_string();
            let approved = names.read().unwrap_or_else(|e| e.into_inner()).approved(&host);
            let found: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            // One forbidden answer spoils the lot: a name that leads both outside and inside is how
            // someone would try to slip past this.
            if found.is_empty() || !found.iter().all(|a| allowed(trust, approved, a.ip())) {
                return Err("that name leads to an address that isn't allowed".into());
            }
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

fn client(trust: Trust, names: &Arc<RwLock<Names>>) -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("Distrakkl/", env!("CARGO_PKG_VERSION")))
        .dns_resolver(Arc::new(Guard { trust, names: names.clone() }))
        // A proxy named in the environment would look names up itself, out of reach of the check above.
        .no_proxy()
        .timeout(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(8))
        // Following redirects could carry credentials to an address nobody entered.
        .redirect(reqwest::redirect::Policy::none())
        .pool_idle_timeout(Duration::from_secs(30))
        .build()
        .expect("the client settings are valid")
}

impl Net {
    pub fn new() -> Self {
        let names = Arc::<RwLock<Names>>::default();
        Self { admin: client(Trust::Admin, &names), person: client(Trust::Person, &names), names }
    }

    /// For services whose address is part of the program or was entered by an administrator.
    pub fn trusted(&self) -> &reqwest::Client {
        &self.admin
    }

    /// The client to use for an address someone entered, once the address itself is acceptable.
    pub fn to(&self, trust: Trust, url: &Url) -> Result<&reqwest::Client, String> {
        if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() {
            return Err("Enter an address starting with http:// or https://, without a name or password in it.".into());
        }
        let names = self.names.read().unwrap_or_else(|e| e.into_inner());
        let no = || Err("That address isn't allowed. An administrator can approve it in the settings.".to_string());
        // An address written as numbers is never looked up, so the resolver wouldn't see it.
        let literal = match url.host() {
            Some(Host::Ipv4(a)) => Some(IpAddr::V4(a)),
            Some(Host::Ipv6(a)) => Some(IpAddr::V6(a)),
            Some(Host::Domain(d)) => {
                if trust == Trust::Person && names.protected(d) && !names.approved(d) {
                    return no();
                }
                None
            }
            None => return no(),
        };
        if literal.is_some_and(|ip| !allowed(trust, names.approved(&ip.to_string()), ip)) {
            return no();
        }
        Ok(if trust == Trust::Admin { &self.admin } else { &self.person })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn this_computer_and_credential_addresses_are_never_reached() {
        for a in [
            "127.0.0.1",
            "127.9.9.9",
            "0.0.0.0",
            "169.254.169.254",
            "::1",
            "::",
            "fe80::1",
            "::ffff:127.0.0.1",
            "fd00:ec2::254",
            "64:ff9b::7f00:1",
            "64:ff9b::1",
            "2002:7f00:1::",
            "224.0.0.1",
            "255.255.255.255",
        ] {
            assert!(!allowed(Trust::Admin, true, ip(a)), "{a}");
        }
    }

    #[test]
    fn private_addresses_are_for_administrators_and_approved_names() {
        for a in [
            "10.0.0.5",
            "192.168.1.9",
            "172.16.0.1",
            "100.100.1.1",
            "fd12::1",
            "::ffff:10.0.0.5",
            "64:ff9b::a00:5",
            "64:ff9b:1::a00:5",
            "2001::1",
            "198.18.0.1",
        ] {
            assert!(allowed(Trust::Admin, false, ip(a)), "{a}");
            assert!(!allowed(Trust::Person, false, ip(a)), "{a}");
            assert!(allowed(Trust::Person, true, ip(a)), "{a}");
        }
        for a in ["1.1.1.1", "8.8.8.8", "2606:4700::1111", "2001:4860:4860::8888", "100.128.0.1", "172.32.0.1"] {
            assert!(allowed(Trust::Person, false, ip(a)), "{a}");
        }
    }

    #[test]
    fn protected_domains_cover_everything_under_them() {
        let net = Net::new();
        *net.names.write().unwrap() = Names { protected: vec!["example.com".into()], approved: vec!["sonarr.example.com".into()] };
        let ok = |t, u: &str| net.to(t, &u.parse().unwrap()).is_ok();
        assert!(!ok(Trust::Person, "https://example.com"));
        assert!(!ok(Trust::Person, "https://a.b.EXAMPLE.com./x"));
        assert!(ok(Trust::Person, "https://sonarr.example.com"));
        assert!(ok(Trust::Person, "https://notexample.com"));
        assert!(ok(Trust::Admin, "https://radarr.example.com"));
        for bad in [
            "http://127.0.0.1",
            "http://2130706433",
            "http://[::1]:80",
            "http://0x7f.1",
            "ftp://x.test",
            "http://u:p@x.test",
            "http://192.168.0.4",
        ] {
            assert!(!ok(Trust::Person, bad), "{bad}");
        }
        assert!(ok(Trust::Admin, "http://192.168.0.4:8989"));
        assert!(!ok(Trust::Admin, "http://127.0.0.1:8989"));
    }

    #[tokio::test]
    async fn a_name_that_leads_here_is_refused_when_connecting() {
        // "localhost" passes the check on the address itself; only looking it up shows where it goes.
        let net = Net::new();
        let url: Url = "http://localhost:1/".parse().unwrap();
        for t in [Trust::Admin, Trust::Person] {
            let e = net.to(t, &url).unwrap().get(url.clone()).send().await.unwrap_err();
            assert!(format!("{e:?}").contains("isn't allowed"), "{e:?}");
        }
    }
}
