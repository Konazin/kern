//! Pages of the internet, only for the web tools that the person turned on.

use std::net::{IpAddr, ToSocketAddrs};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use ureq::Agent;

use crate::Cancel;
use crate::http::tls;

const PATIENCE: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(50);
const LARGEST: u64 = 2 << 20;
const REDIRECTS: usize = 5;
/// Some sites refuse a request that does not look like a browser's, and this one still says who it is.
const NAME: &str = concat!("Mozilla/5.0 (compatible; Kern/", env!("CARGO_PKG_VERSION"), ")");

/// Gets a page. With `outside`, it refuses addresses of this computer and of the network of the house: a page could
/// tell the model to go and read them.
pub fn page(url: &str, outside: bool, cancel: &Cancel) -> Result<String, String> {
    let (sender, receiver) = mpsc::channel();
    let url = url.to_string();
    thread::spawn(move || {
        let _ = sender.send(follow(url, outside));
    });
    loop {
        match receiver.recv_timeout(POLL) {
            Ok(result) => return result,
            Err(RecvTimeoutError::Timeout) if !cancel.is_cancelled() => {}
            Err(_) => return Err("stopped".into()),
        }
    }
}

fn follow(mut url: String, outside: bool) -> Result<String, String> {
    let config = Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(PATIENCE))
        .user_agent(NAME)
        .tls_config(tls())
        .build();
    let agent: Agent = config.into();
    // Each address on the way is checked too.
    for _ in 0..=REDIRECTS {
        let address = url.parse::<ureq::http::Uri>().ok();
        let address = address
            .filter(|address| matches!(address.scheme_str(), Some("http" | "https")))
            .ok_or_else(|| format!("'{url}' is not an address that starts with https:// or http://"))?;
        let host = address.host().unwrap_or_default().trim_matches(['[', ']']);
        if outside && inside(host) {
            return Err(format!("{host} is on this computer or its network, and this tool only reads the internet"));
        }
        let mut response = agent.get(&url).call().map_err(|error| error.to_string())?;
        let status = response.status();
        if let Some(next) = response.headers().get("location").filter(|_| status.is_redirection()) {
            let next = next.to_str().map_err(|error| error.to_string())?;
            let site = format!(
                "{}://{}",
                address.scheme_str().unwrap_or("https"),
                address.authority().map_or("", |a| a.as_str())
            );
            url = match next {
                _ if next.contains("://") => next.into(),
                _ if next.starts_with("//") => format!("{}:{next}", address.scheme_str().unwrap_or("https")),
                _ if next.starts_with('/') => site + next,
                _ => site + address.path().rsplit_once('/').map_or("", |(folder, _)| folder) + "/" + next,
            };
            continue;
        }
        if !status.is_success() {
            return Err(format!("the site answered {status}"));
        }
        let kind = response.body().mime_type().unwrap_or("text/html").to_string();
        if !["text/", "json", "xml"].iter().any(|text| kind.contains(text)) {
            return Err(format!("it is not a page, but {kind}"));
        }
        return response
            .body_mut()
            .with_config()
            .limit(LARGEST)
            .lossy_utf8(true)
            .read_to_string()
            .map_err(|error| error.to_string());
    }
    Err("the address keeps sending to another one".into())
}

/// Whether the name leads to this computer or to a private network.
fn inside(host: &str) -> bool {
    let private = |ip: IpAddr| match ip.to_canonical() {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || a == 0
                || (a == 100 && (64..128).contains(&b))
                || a >= 224
        }
        IpAddr::V6(ip) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
                || ip.is_multicast()
        }
    };
    if let Ok(ip) = host.parse() {
        return private(ip);
    }
    let name = host.trim_end_matches('.').to_lowercase();
    // A name that nobody finds fails later, with a better reason.
    !name.contains('.')
        || name.ends_with(".local")
        || (name.as_str(), 443).to_socket_addrs().is_ok_and(|mut all| all.any(|found| private(found.ip())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_network_of_the_house_is_not_the_internet() {
        for host in [
            "localhost",
            "127.0.0.1",
            "10.0.0.2",
            "192.168.1.1",
            "172.16.0.1",
            "169.254.169.254",
            "0.0.0.0",
            "::1",
            "fd00::1",
            "::ffff:127.0.0.1",
            "router",
            "tv.local",
            "100.64.0.1",
        ] {
            assert!(inside(host), "{host}");
        }
        assert!(!inside("1.1.1.1") && !inside("2606:4700:4700::1111"));
    }

    #[test]
    fn only_pages_of_the_internet_are_read() {
        let error = |url| page(url, true, &Cancel::default()).unwrap_err();
        assert!(error("file:///etc/passwd").contains("https://"));
        assert!(error("http://127.0.0.1:1/").contains("this computer"));
        assert!(error("http://2130706433/").contains("this computer"));
    }
}
