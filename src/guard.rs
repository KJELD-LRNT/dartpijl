//! Login protection, the in-app counterpart of fail2ban. Behind a reverse
//! proxy fail2ban on this machine would only see (and ban) the proxy, so the
//! app itself counts failures per account and per real client IP:
//!
//! - 5 failed logins on one account within 15 minutes lock that account for
//!   the rest of the window;
//! - 20 failed logins from one IP within 15 minutes block that IP likewise.
//!
//! State is in memory: a restart of the service clears every lock (the way
//! for an admin to unlock someone at once).

use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::Mutex;

pub const WINDOW_SECS: i64 = 15 * 60;
pub const ACCOUNT_LIMIT: usize = 5;
pub const IP_LIMIT: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Blocked {
    /// When the oldest failure leaves the window.
    pub until: i64,
}

impl Blocked {
    /// Whole minutes left, at least 1 (for the Dutch message).
    pub fn minutes_left(&self, now: i64) -> i64 {
        ((self.until - now).max(0) + 59) / 60
    }
}

#[derive(Default)]
struct Inner {
    accounts: HashMap<String, VecDeque<i64>>,
    ips: HashMap<IpAddr, VecDeque<i64>>,
}

#[derive(Default)]
pub struct LoginGuard {
    inner: Mutex<Inner>,
}

fn prune(list: &mut VecDeque<i64>, now: i64) {
    while list.front().is_some_and(|t| now - t >= WINDOW_SECS) {
        list.pop_front();
    }
}

fn blocked(list: Option<&mut VecDeque<i64>>, limit: usize, now: i64) -> Option<Blocked> {
    let list = list?;
    prune(list, now);
    (list.len() >= limit).then(|| Blocked {
        until: list.front().map_or(now, |t| t + WINDOW_SECS),
    })
}

fn key(account: &str) -> String {
    account.trim().to_lowercase()
}

impl LoginGuard {
    /// Is a login for this account from this IP allowed right now?
    pub fn check(&self, account: &str, ip: IpAddr, now: i64) -> Result<(), Blocked> {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let by_ip = blocked(inner.ips.get_mut(&ip), IP_LIMIT, now);
        let by_account = blocked(inner.accounts.get_mut(&key(account)), ACCOUNT_LIMIT, now);
        match (by_ip, by_account) {
            (None, None) => Ok(()),
            (a, b) => Err(Blocked {
                until: a.map_or(0, |x| x.until).max(b.map_or(0, |x| x.until)),
            }),
        }
    }

    pub fn failure(&self, account: &str, ip: IpAddr, now: i64) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        inner
            .accounts
            .entry(key(account))
            .or_default()
            .push_back(now);
        inner.ips.entry(ip).or_default().push_back(now);
        // Keep memory bounded: forget lists that only hold old failures.
        if inner.ips.len() > 10_000 || inner.accounts.len() > 10_000 {
            inner
                .ips
                .retain(|_, l| l.back().is_some_and(|t| now - t < WINDOW_SECS));
            inner
                .accounts
                .retain(|_, l| l.back().is_some_and(|t| now - t < WINDOW_SECS));
        }
    }

    /// A good password clears the account's failures (not the IP's).
    pub fn success(&self, account: &str) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        inner.accounts.remove(&key(account));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(last: u8) -> IpAddr {
        IpAddr::from([203, 0, 113, last])
    }

    #[test]
    fn five_failures_lock_the_account() {
        let g = LoginGuard::default();
        for t in 0..5 {
            assert!(g.check("Piet@x.nl", ip(1), t).is_ok());
            g.failure("piet@x.nl", ip(1), t);
        }
        let blocked = g
            .check("PIET@x.nl", ip(2), 10)
            .expect_err("locked, also from another IP");
        assert_eq!(blocked.until, WINDOW_SECS);
        assert_eq!(blocked.minutes_left(10), 15);
        // Other accounts are fine.
        assert!(g.check("anna@x.nl", ip(1), 10).is_ok());
        // The lock ends when the oldest failure leaves the window.
        assert!(g.check("piet@x.nl", ip(1), WINDOW_SECS).is_ok());
    }

    #[test]
    fn many_failures_block_the_ip() {
        let g = LoginGuard::default();
        for n in 0..20 {
            g.failure(&format!("user{n}@x.nl"), ip(9), n);
        }
        assert!(g.check("new@x.nl", ip(9), 30).is_err());
        assert!(g.check("new@x.nl", ip(8), 30).is_ok());
    }

    #[test]
    fn success_clears_the_account() {
        let g = LoginGuard::default();
        for t in 0..4 {
            g.failure("piet@x.nl", ip(1), t);
        }
        g.success("piet@x.nl");
        g.failure("piet@x.nl", ip(1), 5);
        assert!(g.check("piet@x.nl", ip(1), 6).is_ok());
    }
}
