//! A small in-memory token bucket per client, for the public sign-in routes.
//!
//! Cloudflare limits `/api` at the edge too; this keeps one address from
//! hammering invite codes, login links and the code swap even if that rule
//! changes. One process serves Thuis, so memory is enough.
//!
//! * The client is the TCP peer, or the address in `CF-Connecting-IP` when
//!   the peer is a trusted proxy ([`TrustedProxies`], `THUIS_TRUSTED_PROXIES`;
//!   by default any private address, which is where cloudflared connects
//!   from). Anyone else could put any address in that header and get a fresh
//!   allowance with every request.
//! * IPv6 clients are counted per /64 (one household's or one server's
//!   share), IPv4 clients per address: a single IPv6 network cannot become
//!   thousands of clients.
//! * The table holds at most [`MAX_CLIENTS`] buckets. When it is full of
//!   active clients, the one closest to a full allowance is dropped (it
//!   loses the least), never the whole table: flooding it with new clients
//!   does not reset anyone's limit.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::config::RateLimitSettings;

/// Buckets kept before the fullest is dropped for a new client.
pub const MAX_CLIENTS: usize = 10_000;

/// Per-client token buckets.
#[derive(Debug)]
pub struct RateLimiter {
    burst: f64,
    per_second: f64,
    buckets: Mutex<HashMap<String, Bucket>>,
}

#[derive(Debug, Clone, Copy)]
struct Bucket {
    tokens: f64,
    at: Instant,
}

impl RateLimiter {
    /// A limiter allowing `burst` requests at once, refilled at `per_minute`.
    pub fn new(settings: RateLimitSettings) -> Self {
        Self {
            burst: f64::from(settings.burst.max(1)),
            per_second: f64::from(settings.per_minute.max(1)) / 60.0,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    /// Takes one token for `client` (a [`client_key`]). `Err` carries how
    /// long to wait before the next request is allowed.
    pub fn check(&self, client: &str) -> Result<(), Duration> {
        self.check_at(client, Instant::now())
    }

    fn check_at(&self, client: &str, now: Instant) -> Result<(), Duration> {
        let mut buckets = self.buckets.lock().unwrap_or_else(PoisonError::into_inner);
        if buckets.len() >= MAX_CLIENTS && !buckets.contains_key(client) {
            self.make_room(&mut buckets, now);
        }
        let bucket = buckets.entry(client.to_owned()).or_insert(Bucket {
            tokens: self.burst,
            at: now,
        });
        bucket.tokens = self.refilled(bucket, now);
        bucket.at = now;
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            Ok(())
        } else {
            let wait = (1.0 - bucket.tokens) / self.per_second;
            Err(Duration::from_secs_f64(wait.max(1.0)))
        }
    }

    fn refilled(&self, bucket: &Bucket, now: Instant) -> f64 {
        let elapsed = now.saturating_duration_since(bucket.at).as_secs_f64();
        (bucket.tokens + elapsed * self.per_second).min(self.burst)
    }

    /// Drops buckets that have refilled completely (housekeeping).
    pub fn prune(&self) {
        let mut buckets = self.buckets.lock().unwrap_or_else(PoisonError::into_inner);
        self.prune_locked(&mut buckets, Instant::now());
    }

    fn prune_locked(&self, buckets: &mut HashMap<String, Bucket>, now: Instant) {
        buckets.retain(|_, b| self.refilled(b, now) < self.burst);
    }

    /// Frees one place: drops the refilled buckets, and if every client is
    /// still active, the one with the most tokens left. A client that used
    /// up its allowance is the last to go, so new clients cannot reset it.
    fn make_room(&self, buckets: &mut HashMap<String, Bucket>, now: Instant) {
        self.prune_locked(buckets, now);
        if buckets.len() < MAX_CLIENTS {
            return;
        }
        let fullest = buckets
            .iter()
            .max_by(|a, b| self.refilled(a.1, now).total_cmp(&self.refilled(b.1, now)))
            .map(|(key, _)| key.clone());
        if let Some(key) = fullest {
            buckets.remove(&key);
        }
    }

    /// Number of clients tracked (tests, metrics).
    pub fn tracked(&self) -> usize {
        self.buckets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

/// Which TCP peers may name the real client in `CF-Connecting-IP`
/// (`THUIS_TRUSTED_PROXIES`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum TrustedProxies {
    /// Peers on private, loopback, link-local or shared addresses (the
    /// default): cloudflared on a Docker network. Nothing outside the
    /// machine's networks can then choose its own rate-limit key.
    #[default]
    Private,
    /// Never: the peer address is always the client.
    Nobody,
    /// Only these networks (`172.18.0.0/16`, `10.0.0.5`).
    Networks(Vec<Network>),
}

/// An IP network: an address and a prefix length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Network {
    addr: IpAddr,
    prefix: u8,
}

impl Network {
    /// Parses `10.0.0.0/8`, `fd00::/8` or a single address.
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        let (addr, prefix) = match raw.split_once('/') {
            Some((addr, prefix)) => (addr.parse::<IpAddr>().ok()?, prefix.parse::<u8>().ok()?),
            None => {
                let addr = raw.parse::<IpAddr>().ok()?;
                (addr, if addr.is_ipv4() { 32 } else { 128 })
            }
        };
        let max = if addr.is_ipv4() { 32 } else { 128 };
        (prefix <= max).then_some(Self { addr, prefix })
    }

    /// Whether `ip` is in this network.
    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.addr, unmap(ip)) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => {
                let mask = u32::MAX
                    .checked_shl(32 - u32::from(self.prefix))
                    .unwrap_or(0);
                u32::from(net) & mask == u32::from(ip) & mask
            }
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                let mask = u128::MAX
                    .checked_shl(128 - u32::from(self.prefix))
                    .unwrap_or(0);
                u128::from(net) & mask == u128::from(ip) & mask
            }
            _ => false,
        }
    }
}

impl TrustedProxies {
    /// `private` (or unset), `none`, or a comma-separated list of addresses
    /// and networks. `None` when the text is not one of those.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "" | "private" => Some(Self::Private),
            "none" => Some(Self::Nobody),
            list => list
                .split(',')
                .map(Network::parse)
                .collect::<Option<Vec<_>>>()
                .filter(|n| !n.is_empty())
                .map(Self::Networks),
        }
    }

    /// Whether a request from `peer` may name its client.
    pub fn trusts(&self, peer: IpAddr) -> bool {
        match self {
            Self::Private => is_private(unmap(peer)),
            Self::Nobody => false,
            Self::Networks(networks) => networks.iter().any(|n| n.contains(peer)),
        }
    }
}

fn unmap(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        IpAddr::V4(_) => ip,
    }
}

fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                // 100.64.0.0/10, carrier-grade NAT and Tailscale.
                || (v4.octets()[0] == 100 && (v4.octets()[1] & 0xc0) == 64)
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                // fc00::/7 (unique local) and fe80::/10 (link-local).
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

/// The rate-limit key of a request: the client named in `CF-Connecting-IP`
/// when the TCP `peer` is trusted to say so (or when there is no peer: a
/// request made inside the process, as in tests), else the peer. IPv4
/// clients count per address, IPv6 clients per /64.
pub fn client_key(
    trusted: &TrustedProxies,
    peer: Option<IpAddr>,
    forwarded: Option<IpAddr>,
) -> String {
    let believe_header = peer.is_none_or(|p| trusted.trusts(p));
    let client = if believe_header {
        forwarded.or(peer)
    } else {
        peer
    };
    match client.map(unmap) {
        None => "unknown".to_owned(),
        Some(IpAddr::V4(v4)) => v4.to_string(),
        Some(IpAddr::V6(v6)) => {
            let net = u128::from(v6) & (u128::MAX << 64);
            format!("{}/64", Ipv6Addr::from(net))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn allows_a_burst_then_refills() {
        let limiter = RateLimiter::new(RateLimitSettings {
            burst: 3,
            per_minute: 60,
        });
        let t0 = Instant::now();
        for _ in 0..3 {
            assert!(limiter.check_at("1.2.3.4", t0).is_ok());
        }
        let wait = limiter.check_at("1.2.3.4", t0).unwrap_err();
        assert!(wait >= Duration::from_secs(1));
        // Another client has its own bucket.
        assert!(limiter.check_at("5.6.7.8", t0).is_ok());
        // One token per second comes back.
        assert!(
            limiter
                .check_at("1.2.3.4", t0 + Duration::from_secs(1))
                .is_ok()
        );
        assert!(
            limiter
                .check_at("1.2.3.4", t0 + Duration::from_secs(1))
                .is_err()
        );
        assert_eq!(limiter.tracked(), 2);
    }

    #[test]
    fn a_flood_of_new_clients_does_not_reset_a_blocked_one() {
        let limiter = RateLimiter::new(RateLimitSettings {
            burst: 30,
            per_minute: 30,
        });
        let t0 = Instant::now();
        for _ in 0..30 {
            assert!(limiter.check_at("198.51.100.8", t0).is_ok());
        }
        assert!(limiter.check_at("198.51.100.8", t0).is_err());
        // More fresh clients than the table holds, all at once.
        for n in 0..MAX_CLIENTS + 50 {
            assert!(limiter.check_at(&format!("client-{n}"), t0).is_ok());
        }
        assert_eq!(limiter.tracked(), MAX_CLIENTS);
        // Still blocked: it had the fewest tokens, so it was never dropped.
        let later = t0 + Duration::from_secs(2);
        assert!(limiter.check_at("198.51.100.8", later).is_ok()); // 1 token refilled
        assert!(limiter.check_at("198.51.100.8", later).is_err());
    }

    #[test]
    fn keys_count_ipv6_per_64_and_believe_only_trusted_proxies() {
        let private = TrustedProxies::Private;
        let cf = Some(ip("203.0.113.7"));
        // cloudflared on a Docker network: the header names the client.
        assert_eq!(
            client_key(&private, Some(ip("172.18.0.5")), cf),
            "203.0.113.7"
        );
        assert_eq!(client_key(&private, Some(ip("fd00::5")), cf), "203.0.113.7");
        // A public peer cannot choose its key.
        assert_eq!(
            client_key(&private, Some(ip("198.51.100.9")), cf),
            "198.51.100.9"
        );
        assert_eq!(
            client_key(&TrustedProxies::Nobody, Some(ip("172.18.0.5")), cf),
            "172.18.0.5"
        );
        let only = TrustedProxies::parse("10.1.0.0/16, 192.0.2.10").unwrap();
        assert_eq!(client_key(&only, Some(ip("10.1.200.3")), cf), "203.0.113.7");
        assert_eq!(client_key(&only, Some(ip("192.0.2.10")), cf), "203.0.113.7");
        assert_eq!(client_key(&only, Some(ip("10.2.0.1")), cf), "10.2.0.1");
        // In-process requests (tests) have no peer.
        assert_eq!(client_key(&private, None, cf), "203.0.113.7");
        assert_eq!(client_key(&private, None, None), "unknown");
        // One /64 is one client; IPv4-mapped addresses are IPv4.
        let a = client_key(&private, None, Some(ip("2001:db8:9:7::1")));
        let b = client_key(&private, None, Some(ip("2001:db8:9:7:ffff::2")));
        assert_eq!(a, "2001:db8:9:7::/64");
        assert_eq!(a, b);
        assert_ne!(a, client_key(&private, None, Some(ip("2001:db8:9:8::1"))));
        assert_eq!(
            client_key(&private, None, Some(ip("::ffff:198.51.100.8"))),
            "198.51.100.8"
        );
        assert_eq!(
            client_key(&private, Some(ip("::ffff:172.18.0.5")), cf),
            "203.0.113.7"
        );
    }

    #[test]
    fn trusted_proxies_parse() {
        assert_eq!(TrustedProxies::parse(""), Some(TrustedProxies::Private));
        assert_eq!(
            TrustedProxies::parse("private"),
            Some(TrustedProxies::Private)
        );
        assert_eq!(TrustedProxies::parse("none"), Some(TrustedProxies::Nobody));
        assert!(TrustedProxies::parse("10.0.0.0/33").is_none());
        assert!(TrustedProxies::parse("10.0.0.0/8,,").is_none());
        assert!(TrustedProxies::parse("not-an-ip").is_none());
        let v6 = TrustedProxies::parse("fd00::/8").unwrap();
        assert!(v6.trusts(ip("fd12::1")));
        assert!(!v6.trusts(ip("fe80::1")));
        let all = TrustedProxies::parse("0.0.0.0/0").unwrap();
        assert!(all.trusts(ip("8.8.8.8")));
        assert!(!all.trusts(ip("2001:db8::1")));
        assert!(TrustedProxies::Private.trusts(ip("100.100.1.1")));
        assert!(!TrustedProxies::Private.trusts(ip("100.128.0.1")));
        assert!(!TrustedProxies::Private.trusts(ip("192.0.2.1")));
    }
}
