//! Read-only evidence from the staged file used for this successful connection.
//! Neither selects a key nor changes the trust decision made by OpenSSH.
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::runtime::{ActiveTunnelMeta, HostHopSummary};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct KeyRecord {
    algorithm: String,
    fingerprint: String,
    added: bool,
}

#[derive(Default, Clone, Serialize)]
pub(crate) struct Records {
    pub(crate) jump: Option<KeyRecord>,
    pub(crate) target: Option<KeyRecord>,
}

impl Records {
    pub(super) fn from_stage(meta: &ActiveTunnelMeta, original: &[u8], staged: &[u8]) -> Self {
        let record =
            |host: &HostHopSummary| unique_record(&host.hostname, host.port, original, staged);
        Self {
            jump: meta.jump_hop.as_ref().and_then(record),
            target: meta.target_hop.as_ref().and_then(record),
        }
    }
}

fn unique_record(host: &str, port: u16, original: &[u8], staged: &[u8]) -> Option<KeyRecord> {
    let bare = host.trim().trim_matches(['[', ']']);
    let lookup = if port == 22 {
        bare.to_owned()
    } else {
        format!("[{bare}]:{port}")
    };
    // Avoid guessing among aliases, host certificates, hashed names or multiple keys.
    let mut rows = super::key_lines(staged).filter(|line| {
        super::plain_name(line).is_some_and(|name| name.eq_ignore_ascii_case(lookup.as_bytes()))
    });
    let line = rows.next()?;
    if rows.next().is_some() || line.len() > 16 * 1024 {
        return None;
    }
    let mut fields = line
        .split(u8::is_ascii_whitespace)
        .filter(|f| !f.is_empty());
    fields.next()?;
    let algo = fields.next()?;
    if !matches!(
        algo,
        b"ssh-ed25519"
            | b"ssh-rsa"
            | b"ecdsa-sha2-nistp256"
            | b"ecdsa-sha2-nistp384"
            | b"ecdsa-sha2-nistp521"
    ) {
        return None;
    }
    let encoded = fields.next()?;
    let blob = STANDARD.decode(encoded).ok()?;
    let n = u32::from_be_bytes(blob.get(..4)?.try_into().ok()?) as usize;
    if n != algo.len() || blob.get(4..4 + n)? != algo || blob.len() <= 4 + n {
        return None;
    }
    Some(KeyRecord {
        algorithm: std::str::from_utf8(algo).ok()?.to_owned(),
        fingerprint: format!("SHA256:{}", STANDARD_NO_PAD.encode(Sha256::digest(blob))),
        added: !super::key_lines(original).any(|old| old == line),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separates_default_and_scoped_ports_and_never_guesses_ambiguous_keys() {
        let mut fake = b"\0\0\0\x0bssh-ed25519\0\0\0\x20".to_vec();
        fake.extend_from_slice(&[1; 32]);
        let key = STANDARD.encode(&fake);
        let old = format!("host ssh-ed25519 {key}\n");
        let new = format!("{old}[HOST]:2200 ssh-ed25519 {key}\n");
        let find = |port, file: &str| unique_record("host", port, old.as_bytes(), file.as_bytes());
        assert!(!find(22, &new).unwrap().added);
        let seen = find(2200, &new).unwrap();
        assert!(seen.added);
        assert_eq!(seen.fingerprint.len(), 50);
        assert!(seen.fingerprint.starts_with("SHA256:"));
        assert!(find(2201, &new).is_none());
        assert!(find(22, &format!("{new}{old}")).is_none());
        assert!(find(22, &old.replace("host", "host,alias")).is_none());
        assert!(find(22, &old.replace("host", "|1|name|hash")).is_none());
        assert!(find(22, &old.replace("ssh-ed25519", "ssh-rsa")).is_none());
        assert!(find(22, "host ssh-rsa invalid-encoded-key").is_none());
    }
}
