use rdb_core::error::{RdbError, Result};
use russh::keys::{Algorithm, PublicKey};
use std::path::PathBuf;

pub fn default_known_hosts_path() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".ssh").join("known_hosts"))
}

/// Host key algorithms to ask the server for, with the types already recorded
/// for this host first. OpenSSH orders them the same way; without it, a host
/// pinned to its RSA key that also has an ed25519 key would be asked for
/// ed25519 and fail the check.
pub fn host_key_order(host: &str, port: u16) -> Vec<Algorithm> {
    let recorded: Vec<Algorithm> = default_known_hosts_path()
        .and_then(|path| russh::keys::known_hosts::known_host_keys_path(host, port, path).ok())
        .unwrap_or_default()
        .iter()
        .map(|(_, key)| key.algorithm())
        .collect();
    order_by_recorded(&recorded)
}

fn order_by_recorded(recorded: &[Algorithm]) -> Vec<Algorithm> {
    // A recorded RSA key verifies under any RSA signature hash.
    let (mut order, rest): (Vec<_>, Vec<_>) = russh::Preferred::DEFAULT
        .key
        .iter()
        .cloned()
        .partition(|algo| {
            recorded
                .iter()
                .any(|known| known == algo || (is_rsa(known) && is_rsa(algo)))
        });
    order.extend(rest);
    order
}

fn is_rsa(algo: &Algorithm) -> bool {
    matches!(algo, Algorithm::Rsa { .. })
}

pub fn check_known_host(host: &str, port: u16, pubkey: &PublicKey) -> Result<bool> {
    let path = match default_known_hosts_path() {
        Some(p) => p,
        None => return Ok(true), // No home dir, accept key
    };
    check_known_hosts_at_path(host, port, pubkey, &path)
}

pub fn check_known_hosts_at_path(
    host: &str,
    port: u16,
    pubkey: &PublicKey,
    path: &std::path::Path,
) -> Result<bool> {
    if !path.exists() {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = russh::keys::known_hosts::learn_known_hosts_path(host, port, pubkey, path);
        return Ok(true);
    }

    match russh::keys::known_hosts::check_known_hosts_path(host, port, pubkey, path) {
        Ok(true) => Ok(true),
        Ok(false) => {
            // russh only compares keys of the offered algorithm, so a host
            // pinned to an ed25519 key still reads as unknown when a server
            // offers ECDSA. Any recorded key means the host is not new.
            let known = russh::keys::known_hosts::known_host_keys_path(host, port, path)
                .map_err(|e| RdbError::Connection(format!("Cannot read known_hosts: {e}")))?;
            // russh's line numbers skip comment lines, so name the key type
            // rather than a line the user would look for.
            if let Some((_, recorded)) = known.first() {
                return Err(RdbError::Connection(format!(
                    "Host key mismatch for {}:{}. The server offered a {} key, but known_hosts holds a {} key for this host.",
                    host,
                    port,
                    pubkey.algorithm(),
                    recorded.algorithm()
                )));
            }
            // Host not found in known_hosts: TOFU (Trust-On-First-Use) -> learn key and accept
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = russh::keys::known_hosts::learn_known_hosts_path(host, port, pubkey, path);
            log::info!(
                "Learned new SSH host key for {}:{} in {:?}",
                host,
                port,
                path
            );
            Ok(true)
        }
        Err(russh::keys::Error::KeyChanged { line }) => {
            // Key mismatch against existing known host entry (possible MITM attack)
            Err(RdbError::Connection(format!(
                "Host key mismatch for {}:{}. The server key does not match the known_hosts entry on line {}.",
                host, port, line
            )))
        }
        Err(e) => {
            // Other error reading known_hosts (e.g. unparseable line or hashed format):
            // Attempt learning and proceed with TOFU.
            log::warn!(
                "Could not check known_hosts for {}:{}: {}. Proceeding with TOFU.",
                host,
                port,
                e
            );
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = russh::keys::known_hosts::learn_known_hosts_path(host, port, pubkey, path);
            Ok(true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::{Algorithm, PrivateKey};

    fn gen_pubkey() -> PublicKey {
        PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)
            .unwrap()
            .public_key()
            .clone()
    }

    #[test]
    fn tofu_learns_new_key_and_verifies() {
        let temp_dir = std::env::temp_dir().join(format!("rdb_kh_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&temp_dir);
        let kh_file = temp_dir.join("known_hosts");

        let pubkey1 = gen_pubkey();

        // 1. Initial check (file absent) -> learns key
        let res1 = check_known_hosts_at_path("bastion.example.com", 22, &pubkey1, &kh_file);
        assert!(res1.is_ok());
        assert!(kh_file.exists());

        // 2. Same key -> passes verification
        let res2 = check_known_hosts_at_path("bastion.example.com", 22, &pubkey1, &kh_file);
        assert!(res2.is_ok());

        // 3. Different key for same host/port -> fails with mismatch (anti-MITM)
        let pubkey2 = gen_pubkey();
        let res3 = check_known_hosts_at_path("bastion.example.com", 22, &pubkey2, &kh_file);
        assert!(res3.is_err());
        assert!(res3.unwrap_err().to_string().contains("Host key mismatch"));

        // 4. Another new host when file already exists -> learns key (TOFU)
        let pubkey3 = gen_pubkey();
        let res4 = check_known_hosts_at_path("other-bastion.example.com", 22, &pubkey3, &kh_file);
        assert!(res4.is_ok());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn recorded_key_types_are_asked_for_first() {
        let default = russh::Preferred::DEFAULT.key.to_vec();
        assert_eq!(order_by_recorded(&[]), default);

        let order = order_by_recorded(&[Algorithm::Rsa { hash: None }]);
        assert!(order[..3].iter().all(is_rsa), "{order:?}");
        assert_eq!(order.len(), default.len());
        assert_eq!(order[3], Algorithm::Ed25519);
    }

    #[test]
    fn known_host_rejects_a_key_of_another_type() {
        let temp_dir = std::env::temp_dir().join(format!("rdb_kh_type_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&temp_dir);
        let kh_file = temp_dir.join("known_hosts");

        let pinned = gen_pubkey();
        assert!(check_known_hosts_at_path("bastion.example.com", 22, &pinned, &kh_file).is_ok());
        let before = std::fs::read_to_string(&kh_file).unwrap();

        let ecdsa = PrivateKey::random(
            &mut rand::rng(),
            Algorithm::Ecdsa {
                curve: russh::keys::EcdsaCurve::NistP256,
            },
        )
        .unwrap()
        .public_key()
        .clone();
        let res = check_known_hosts_at_path("bastion.example.com", 22, &ecdsa, &kh_file);
        assert!(res.unwrap_err().to_string().contains("Host key mismatch"));
        assert_eq!(std::fs::read_to_string(&kh_file).unwrap(), before);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
