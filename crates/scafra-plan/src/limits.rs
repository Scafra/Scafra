//! Values that limits are written with, in the configuration and in macros.

use std::{net::IpAddr, str::FromStr, time::Duration};

/// How often something can happen, written as `5/1m` or `100/s`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rate {
    /// How many are allowed.
    pub requests: u32,
    /// In how long.
    pub per: Duration,
}

impl FromStr for Rate {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let wrong = || format!("`{text}` is not a rate such as `5/1m`, `100/s` or `1000/24h`");
        let (requests, per) = text.split_once('/').ok_or_else(wrong)?;
        let requests = requests.trim().parse::<u32>().map_err(|_| wrong())?;
        let per = per.trim();
        let digits = per.trim_end_matches(|letter: char| letter.is_ascii_alphabetic());
        let count = match digits {
            "" => 1,
            digits => digits.parse::<u64>().map_err(|_| wrong())?,
        };
        let seconds = match &per[digits.len()..] {
            "s" => 1,
            "m" => 60,
            "h" => 3_600,
            "d" => 86_400,
            _ => return Err(wrong()),
        };
        let per = count.checked_mul(seconds).ok_or_else(wrong)?;
        if requests == 0 || !(1..=30 * 86_400).contains(&per) {
            return Err(wrong());
        }
        Ok(Self {
            requests,
            per: Duration::from_secs(per),
        })
    }
}

/// A network such as `10.0.0.0/8`, or a single address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Network {
    address: IpAddr,
    prefix: u32,
}

impl FromStr for Network {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let wrong = || format!("`{text}` is not an address or a network such as `10.0.0.0/8`");
        let (address, prefix) = match text.split_once('/') {
            Some((address, prefix)) => (address, Some(prefix)),
            None => (text, None),
        };
        let address = address.parse::<IpAddr>().map_err(|_| wrong())?;
        let bits = if address.is_ipv4() { 32 } else { 128 };
        let prefix = prefix
            .map_or(Ok(bits), str::parse::<u32>)
            .map_err(|_| wrong())?;
        if prefix > bits {
            return Err(wrong());
        }
        Ok(Self { address, prefix })
    }
}

impl Network {
    /// Whether this address is in the network.
    pub fn contains(&self, address: IpAddr) -> bool {
        fn same(left: &[u8], right: &[u8], prefix: u32) -> bool {
            left.iter()
                .zip(right)
                .enumerate()
                .all(|(index, (left, right))| {
                    let bits = prefix.saturating_sub(index as u32 * 8).min(8);
                    let mask = u8::MAX.checked_shl(8 - bits).unwrap_or(0);
                    left & mask == right & mask
                })
        }
        match (self.address, address) {
            (IpAddr::V4(own), IpAddr::V4(other)) => {
                same(&own.octets(), &other.octets(), self.prefix)
            }
            (IpAddr::V6(own), IpAddr::V6(other)) => {
                same(&own.octets(), &other.octets(), self.prefix)
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_are_read() {
        let rate = |text: &str| text.parse::<Rate>().map(|rate| (rate.requests, rate.per));
        assert_eq!(rate("5/1m"), Ok((5, Duration::from_secs(60))));
        assert_eq!(rate("100/s"), Ok((100, Duration::from_secs(1))));
        for wrong in ["5", "0/1m", "5/0s", "5/1y", "x/1m", "5/", "5/1ms"] {
            assert!(rate(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn networks_are_read() {
        let network = "192.168.4.0/22".parse::<Network>().expect("a network");
        assert!(network.contains("192.168.7.255".parse().expect("an address")));
        assert!(!network.contains("192.168.8.0".parse().expect("an address")));
        for wrong in ["10.0.0.0/33", "10.0.0", "10.0.0.0/x"] {
            assert!(wrong.parse::<Network>().is_err(), "{wrong}");
        }
    }
}
