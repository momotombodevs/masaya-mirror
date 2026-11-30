//! Wireless debugging by QR code. Ports `QrPairingService` from the removed Electron app: the Mac
//! shows a QR with a random name and password, the phone scans it and announces a pairing service
//! with that name over mDNS, adb pairs with it, then connects to the phone's connect service.
//!
//! Cancelling is dropping the future: nothing outlives it.

use std::future::Future;
use std::time::Duration;

use super::device::{MdnsKind, MdnsService};
use crate::error::AdbError;
use crate::i18n::{Locale, Msg};

/// The password's alphabet: no `I`, `l`, `O`, `0` or `1`, which read alike.
const PASSWORD_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
const PASSWORD_LENGTH: usize = 12;
const HEX: &[u8] = b"0123456789abcdef";
const NAME_HEX_DIGITS: usize = 6;

/// The name and password one pairing announces. The password is the pairing code: it is never
/// logged.
#[derive(Clone, PartialEq, Eq)]
pub struct PairingCode {
    pub name: String,
    pub password: String,
}

impl std::fmt::Debug for PairingCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PairingCode")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl PairingCode {
    /// A fresh code. `random_below(n)` returns a uniform number in `0..n` from a cryptographic
    /// source (the app passes `arc4random_uniform`).
    pub fn generate(mut random_below: impl FnMut(u32) -> u32) -> Self {
        let mut pick = |alphabet: &[u8]| {
            let index = random_below(alphabet.len() as u32) as usize;
            char::from(alphabet[index % alphabet.len()])
        };
        let suffix: String = (0..NAME_HEX_DIGITS).map(|_| pick(HEX)).collect();
        let password = (0..PASSWORD_LENGTH)
            .map(|_| pick(PASSWORD_ALPHABET))
            .collect();
        Self {
            name: format!("masaya-{suffix}"),
            password,
        }
    }

    /// What the QR encodes, the format Android's "Pair device with QR code" reads.
    pub fn qr_payload(&self) -> String {
        format!("WIFI:T:ADB;S:{};P:{};;", self.name, self.password)
    }
}

fn host_of(address: &str) -> &str {
    address.rsplit_once(':').map_or(address, |(host, _)| host)
}

/// The pairing service the phone announced after scanning the QR of `name`.
pub fn find_pairing<'a>(services: &'a [MdnsService], name: &str) -> Option<&'a MdnsService> {
    services
        .iter()
        .find(|service| service.kind == MdnsKind::Pairing && service.name == name)
}

/// The connect service of the phone that paired from `pairing_address` (same host, its own port).
pub fn find_connect<'a>(
    services: &'a [MdnsService],
    pairing_address: &str,
) -> Option<&'a MdnsService> {
    let host = host_of(pairing_address);
    services
        .iter()
        .find(|service| service.kind == MdnsKind::Connect && host_of(&service.address) == host)
}

/// A device id adb gives a phone connected over the network (`host:port`), the only kind
/// `adb disconnect` takes.
pub fn is_wifi_device_id(id: &str) -> bool {
    let Some((host, port)) = id.rsplit_once(':') else {
        return false;
    };
    let mut host_bytes = host.bytes();
    host_bytes.next().is_some_and(|b| b.is_ascii_alphanumeric())
        && host_bytes.all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        && (1..=5).contains(&port.len())
        && port.bytes().all(|b| b.is_ascii_digit())
}

/// The adb commands a pairing needs, so the flow runs against a fake in tests.
pub trait PairingAdb {
    fn check_mdns(&self) -> impl Future<Output = Result<(), AdbError>>;
    fn list_mdns_services(&self) -> impl Future<Output = Result<Vec<MdnsService>, AdbError>>;
    fn pair(&self, address: &str, code: &str) -> impl Future<Output = Result<String, AdbError>>;
    fn connect(&self, address: &str) -> impl Future<Output = Result<String, AdbError>>;
}

impl PairingAdb for super::AdbCli {
    fn check_mdns(&self) -> impl Future<Output = Result<(), AdbError>> {
        super::AdbCli::check_mdns(self)
    }
    fn list_mdns_services(&self) -> impl Future<Output = Result<Vec<MdnsService>, AdbError>> {
        super::AdbCli::list_mdns_services(self)
    }
    fn pair(&self, address: &str, code: &str) -> impl Future<Output = Result<String, AdbError>> {
        super::AdbCli::pair(self, address, code)
    }
    fn connect(&self, address: &str) -> impl Future<Output = Result<String, AdbError>> {
        super::AdbCli::connect(self, address)
    }
}

/// How long each step waits (Electron's numbers by default).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PairingTiming {
    /// Between two `adb mdns services`.
    pub poll: Duration,
    /// For the phone to scan the QR.
    pub search: Duration,
    /// For the paired phone to announce where to connect.
    pub connect: Duration,
}

impl Default for PairingTiming {
    fn default() -> Self {
        Self {
            poll: Duration::from_millis(1500),
            search: Duration::from_secs(120),
            connect: Duration::from_secs(15),
        }
    }
}

/// How a pairing ended well.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Paired {
    /// Paired and connected: adb lists the phone now.
    Connected { address: String, message: String },
    /// Paired, but the phone has not said where to connect yet: it shows up on its own soon.
    Pending { message: String },
}

impl Paired {
    pub fn message(&self) -> &str {
        match self {
            Self::Connected { message, .. } | Self::Pending { message } => message,
        }
    }
}

async fn wait_for<A: PairingAdb>(
    adb: &A,
    timing: PairingTiming,
    within: Duration,
    find: impl Fn(&[MdnsService]) -> Option<MdnsService>,
) -> Result<Option<MdnsService>, AdbError> {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        if let Some(found) = find(&adb.list_mdns_services().await?) {
            return Ok(Some(found));
        }
        let next = tokio::time::Instant::now() + timing.poll;
        if next >= deadline {
            return Ok(None);
        }
        tokio::time::sleep_until(next).await;
    }
}

/// Waits for the phone that scans the QR of `code`, pairs with it, and connects to it.
pub async fn pair_by_qr<A: PairingAdb>(
    adb: &A,
    code: &PairingCode,
    timing: PairingTiming,
    locale: Locale,
) -> Result<Paired, AdbError> {
    adb.check_mdns().await?;
    let pairing = wait_for(adb, timing, timing.search, |services| {
        find_pairing(services, &code.name).cloned()
    })
    .await?
    .ok_or_else(|| AdbError::Failed(Msg::PairingTimeout.text(locale)))?;

    adb.pair(&pairing.address, &code.password).await?;

    let connect = wait_for(adb, timing, timing.connect, |services| {
        find_connect(services, &pairing.address).cloned()
    })
    .await?;
    let Some(connect) = connect else {
        return Ok(Paired::Pending {
            message: Msg::PairedPending.text(locale),
        });
    };
    let message = adb.connect(&connect.address).await?;
    Ok(Paired::Connected {
        address: connect.address,
        message,
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;

    use super::*;

    fn service(name: &str, kind: MdnsKind, address: &str) -> MdnsService {
        MdnsService {
            name: name.to_owned(),
            kind,
            address: address.to_owned(),
        }
    }

    #[test]
    fn codes_use_the_readable_alphabet_and_the_masaya_prefix() {
        let mut n = 0;
        let code = PairingCode::generate(|below| {
            n += 7;
            n % below
        });
        assert!(code.name.starts_with("masaya-"));
        assert_eq!(code.name.len(), "masaya-".len() + 6);
        assert!(code.name["masaya-".len()..]
            .bytes()
            .all(|b| b.is_ascii_hexdigit()));
        assert_eq!(code.password.len(), 12);
        assert!(code
            .password
            .bytes()
            .all(|b| PASSWORD_ALPHABET.contains(&b)));
    }

    #[test]
    fn an_out_of_range_random_number_cannot_panic() {
        let code = PairingCode::generate(|_| u32::MAX);
        assert_eq!(code.password.len(), 12);
    }

    #[test]
    fn the_qr_is_androids_wifi_adb_format() {
        let code = PairingCode {
            name: "masaya-abc123".into(),
            password: "Abc234".into(),
        };
        assert_eq!(code.qr_payload(), "WIFI:T:ADB;S:masaya-abc123;P:Abc234;;");
    }

    #[test]
    fn debug_output_hides_the_password() {
        let code = PairingCode {
            name: "masaya-abc123".into(),
            password: "SECRETpass22".into(),
        };
        assert!(!format!("{code:?}").contains("SECRET"));
    }

    #[test]
    fn the_pairing_service_must_carry_our_name() {
        let services = [
            service("masaya-other", MdnsKind::Pairing, "10.0.0.2:4000"),
            service("masaya-abc123", MdnsKind::Connect, "10.0.0.3:5000"),
            service("masaya-abc123", MdnsKind::Pairing, "10.0.0.3:4100"),
        ];
        assert_eq!(
            find_pairing(&services, "masaya-abc123").map(|s| s.address.as_str()),
            Some("10.0.0.3:4100")
        );
        assert_eq!(find_pairing(&services, "masaya-zzz"), None);
    }

    #[test]
    fn the_connect_service_is_on_the_paired_host() {
        let services = [
            service("adb-x", MdnsKind::Connect, "10.0.0.2:37000"),
            service("adb-y", MdnsKind::Pairing, "10.0.0.3:41000"),
            service("adb-y", MdnsKind::Connect, "10.0.0.3:37123"),
        ];
        assert_eq!(
            find_connect(&services, "10.0.0.3:41000").map(|s| s.address.as_str()),
            Some("10.0.0.3:37123")
        );
        assert_eq!(find_connect(&services, "10.0.0.9:41000"), None);
    }

    #[test]
    fn only_network_ids_count_as_wifi() {
        for id in ["192.168.1.5:5555", "adb-R5CT.local:37123", "phone-1:1"] {
            assert!(is_wifi_device_id(id), "{id}");
        }
        for id in [
            "R5CT20ABCDE",
            "emulator-5554",
            "192.168.1.5:",
            ":5555",
            "-host:5555",
            "host:123456",
            "host:55a5",
            "[fe80::1]:5555",
            "a b:5555",
        ] {
            assert!(!is_wifi_device_id(id), "{id}");
        }
    }

    struct FakeAdb {
        mdns: Result<(), ()>,
        services: RefCell<VecDeque<Vec<MdnsService>>>,
        pair: Result<(), String>,
        calls: RefCell<Vec<String>>,
    }

    impl FakeAdb {
        fn new(services: Vec<Vec<MdnsService>>) -> Self {
            Self {
                mdns: Ok(()),
                services: RefCell::new(services.into()),
                pair: Ok(()),
                calls: RefCell::new(Vec::new()),
            }
        }
    }

    impl PairingAdb for FakeAdb {
        async fn check_mdns(&self) -> Result<(), AdbError> {
            self.mdns
                .map_err(|()| AdbError::Failed(Msg::MdnsUnsupported.text(Locale::En)))
        }
        async fn list_mdns_services(&self) -> Result<Vec<MdnsService>, AdbError> {
            let mut queue = self.services.borrow_mut();
            Ok(if queue.len() > 1 {
                queue.pop_front().unwrap_or_default()
            } else {
                queue.front().cloned().unwrap_or_default()
            })
        }
        async fn pair(&self, address: &str, code: &str) -> Result<String, AdbError> {
            self.calls
                .borrow_mut()
                .push(format!("pair {address} {code}"));
            self.pair
                .clone()
                .map(|()| "Device paired.".into())
                .map_err(AdbError::Failed)
        }
        async fn connect(&self, address: &str) -> Result<String, AdbError> {
            self.calls.borrow_mut().push(format!("connect {address}"));
            Ok(Msg::ConnectedTo(address).text(Locale::En))
        }
    }

    fn code() -> PairingCode {
        PairingCode {
            name: "masaya-abc123".into(),
            password: "Pass23456789".into(),
        }
    }

    fn fast() -> PairingTiming {
        PairingTiming {
            poll: Duration::from_millis(1),
            search: Duration::from_millis(40),
            connect: Duration::from_millis(40),
        }
    }

    fn run<T>(future: impl Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn pairs_with_the_phone_that_scanned_then_connects_to_it() {
        let adb = FakeAdb::new(vec![
            vec![],
            vec![service(
                "masaya-abc123",
                MdnsKind::Pairing,
                "10.0.0.3:41000",
            )],
            vec![service("adb-y", MdnsKind::Connect, "10.0.0.3:37123")],
        ]);
        let paired = run(pair_by_qr(&adb, &code(), fast(), Locale::En)).unwrap();
        assert_eq!(
            paired,
            Paired::Connected {
                address: "10.0.0.3:37123".into(),
                message: "Connected to 10.0.0.3:37123.".into(),
            }
        );
        assert_eq!(
            *adb.calls.borrow(),
            ["pair 10.0.0.3:41000 Pass23456789", "connect 10.0.0.3:37123"]
        );
    }

    #[test]
    fn a_phone_that_never_scans_times_out() {
        let adb = FakeAdb::new(vec![vec![]]);
        let error = run(pair_by_qr(&adb, &code(), fast(), Locale::Es)).unwrap_err();
        assert_eq!(
            error.user_message(Locale::Es),
            Msg::PairingTimeout.text(Locale::Es)
        );
        assert!(adb.calls.borrow().is_empty());
    }

    #[test]
    fn without_mdns_nothing_is_polled() {
        let mut adb = FakeAdb::new(vec![vec![service(
            "masaya-abc123",
            MdnsKind::Pairing,
            "10.0.0.3:41000",
        )]]);
        adb.mdns = Err(());
        let error = run(pair_by_qr(&adb, &code(), fast(), Locale::En)).unwrap_err();
        assert_eq!(
            error.user_message(Locale::En),
            Msg::MdnsUnsupported.text(Locale::En)
        );
        assert!(adb.calls.borrow().is_empty());
    }

    #[test]
    fn a_failed_pairing_is_adbs_verdict_and_does_not_connect() {
        let mut adb = FakeAdb::new(vec![vec![service(
            "masaya-abc123",
            MdnsKind::Pairing,
            "10.0.0.3:41000",
        )]]);
        adb.pair = Err("Failed: Wrong password or connection was dropped.".into());
        let error = run(pair_by_qr(&adb, &code(), fast(), Locale::En)).unwrap_err();
        assert_eq!(
            error.user_message(Locale::En),
            "Failed: Wrong password or connection was dropped."
        );
        assert_eq!(adb.calls.borrow().len(), 1);
    }

    #[test]
    fn paired_without_a_connect_service_is_pending() {
        let adb = FakeAdb::new(vec![vec![service(
            "masaya-abc123",
            MdnsKind::Pairing,
            "10.0.0.3:41000",
        )]]);
        let paired = run(pair_by_qr(&adb, &code(), fast(), Locale::Es)).unwrap();
        assert_eq!(
            paired,
            Paired::Pending {
                message: Msg::PairedPending.text(Locale::Es)
            }
        );
    }
}
