//! Who sends a request, as far as budgets need to know.
//!
//! A caller is the address that a connection comes from. Behind a proxy that is the
//! proxy, so its operator can name it as trusted. Then the address that this proxy
//! *added* counts, never one that the caller sent along.
use axum::{
	extract::ConnectInfo,
	http::{Extensions, HeaderMap},
};
use std::{
	hash::{BuildHasher, RandomState},
	net::{IpAddr, Ipv6Addr, SocketAddr},
};

const FORWARDED: &str = "x-forwarded-for";

/// One caller, as a number that means nothing outside of this process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Caller(Option<u64>);

impl Caller {
	/// Everybody who can't be told apart.
	pub(super) const UNKNOWN: Self = Self(None);

	#[cfg(test)]
	pub(super) fn numbered(number: u64) -> Self {
		Self(Some(number))
	}
}

pub(super) struct Callers {
	trusted: Vec<IpAddr>,
	/// Its key is random, so that nobody can tell an address from a [`Caller`].
	key: RandomState,
}

/// A caller, and whether somebody named an address that wasn't believed.
pub(super) struct Found {
	pub(super) caller: Caller,
	pub(super) has_untrusted_forward: bool,
}

impl Callers {
	pub(super) fn new(trusted: &[IpAddr]) -> Self {
		Self {
			trusted: trusted.iter().map(IpAddr::to_canonical).collect(),
			key: RandomState::new(),
		}
	}

	pub(super) fn find(&self, extensions: &Extensions, headers: &HeaderMap) -> Found {
		let peer = extensions.get::<ConnectInfo<SocketAddr>>();
		let peer = peer.map(|ConnectInfo(address)| address.ip().to_canonical());
		let caller = peer.map_or(Caller::UNKNOWN, |peer| {
			let from = network(self.origin(peer, headers));
			Caller(Some(self.key.hash_one(from)))
		});
		Found {
			caller,
			has_untrusted_forward: headers.contains_key(FORWARDED)
				&& !peer.is_some_and(|peer| self.trusted.contains(&peer)),
		}
	}

	/// Each proxy adds the address that it was asked from at the end. So the last one is
	/// as good as the proxy that added it, the one before as good as that address, and
	/// so on. The first address that isn't a trusted proxy is the caller.
	fn origin(&self, peer: IpAddr, headers: &HeaderMap) -> IpAddr {
		let mut from = peer;
		let lines = headers.get_all(FORWARDED).iter().rev();
		// A line that isn't text is one unreadable address.
		let mut added = lines.flat_map(|line| line.to_str().unwrap_or("?").rsplit(','));
		while self.trusted.contains(&from)
			&& let Some(address) = added.next().and_then(address)
		{
			from = address;
		}
		from
	}
}

/// Some proxies add the port.
fn address(text: &str) -> Option<IpAddr> {
	let text = text.trim();
	let address = text.parse::<IpAddr>().ok();
	let address = address.or_else(|| Some(text.parse::<SocketAddr>().ok()?.ip()));
	address.map(|address| address.to_canonical())
}

/// The addresses that one customer usually has: one of version 4, and the lower half of
/// version 6.
fn network(address: IpAddr) -> IpAddr {
	match address {
		IpAddr::V4(_) => address,
		IpAddr::V6(address) => Ipv6Addr::from_bits(address.to_bits() >> 64 << 64).into(),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use axum::http::HeaderValue;

	fn origin(trusted: &[&str], peer: &str, forwarded: &[&str]) -> String {
		let trusted: Vec<IpAddr> = trusted.iter().map(|text| text.parse().unwrap()).collect();
		let mut headers = HeaderMap::new();
		for line in forwarded {
			headers.append(FORWARDED, HeaderValue::from_str(line).unwrap());
		}
		let peer = peer.parse::<IpAddr>().unwrap().to_canonical();
		Callers::new(&trusted).origin(peer, &headers).to_string()
	}

	#[test]
	fn only_addresses_that_trusted_proxies_added_count() {
		let near = ["127.0.0.1", "::1"];
		for (trusted, peer, forwarded, expected) in [
			// Nobody is trusted unless the operator says so.
			(&[][..], "127.0.0.1", &["192.0.2.1"][..], "127.0.0.1"),
			(&near, "198.51.100.7", &["192.0.2.1"], "198.51.100.7"),
			(&near, "127.0.0.1", &[], "127.0.0.1"),
			(&near, "127.0.0.1", &["192.0.2.1"], "192.0.2.1"),
			// The caller made up the first ones, also one that looks like a proxy.
			(
				&near,
				"127.0.0.1",
				&["203.0.113.9, 192.0.2.1, 127.0.0.1"],
				"192.0.2.1",
			),
			(
				&near,
				"127.0.0.1",
				&["127.0.0.1, 192.0.2.1", "::1"],
				"192.0.2.1",
			),
			// Several lines are one list, the last line last.
			(
				&near,
				"::ffff:127.0.0.1",
				&["203.0.113.9", "192.0.2.1:4711"],
				"192.0.2.1",
			),
			(&near, "::1", &["[2001:db8::1]:4711"], "2001:db8::1"),
			// What can't be read is left to the proxy that passed it on.
			(&near, "127.0.0.1", &["192.0.2.1, unknown"], "127.0.0.1"),
			(&near, "127.0.0.1", &["192.0.2.1, "], "127.0.0.1"),
			(&near, "127.0.0.1", &["127.0.0.1, ::1"], "127.0.0.1"),
		] {
			assert_eq!(
				origin(trusted, peer, forwarded),
				expected,
				"{peer} {forwarded:?}"
			);
		}
	}

	#[test]
	fn callers_are_networks_without_their_addresses() {
		let callers = Callers::new(&[]);
		let caller = |address: &str| {
			let mut extensions = Extensions::new();
			let address = SocketAddr::new(address.parse().unwrap(), 4711);
			extensions.insert(ConnectInfo(address));
			callers.find(&extensions, &HeaderMap::new()).caller
		};
		assert_eq!(caller("192.0.2.1"), caller("::ffff:192.0.2.1"));
		assert_ne!(caller("192.0.2.1"), caller("192.0.2.2"));
		// Nobody gets more by using more of the addresses that they have.
		assert_eq!(caller("2001:db8:1:2::1"), caller("2001:db8:1:2:ffff::9"));
		assert_ne!(caller("2001:db8:1:2::1"), caller("2001:db8:1:3::1"));
		let unknown = callers.find(&Extensions::new(), &HeaderMap::new());
		assert_eq!(unknown.caller, Caller::UNKNOWN);
		let other_process = Callers::new(&[]);
		let same = network("192.0.2.1".parse().unwrap());
		assert_ne!(callers.key.hash_one(same), other_process.key.hash_one(same));
	}

	#[test]
	fn a_forwarded_address_that_is_not_believed_is_noticed() {
		let mut extensions = Extensions::new();
		extensions.insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 4711))));
		let mut headers = HeaderMap::new();
		let notices = |trusted: &[IpAddr], headers: &HeaderMap| {
			let found = Callers::new(trusted).find(&extensions, headers);
			found.has_untrusted_forward
		};
		assert!(!notices(&[], &headers));
		headers.insert(FORWARDED, HeaderValue::from_static("192.0.2.1"));
		assert!(notices(&[], &headers));
		assert!(!notices(&["127.0.0.1".parse().unwrap()], &headers));
	}
}
