//! The desktop's own forced-command keys: one Ed25519 pair per role, private half in the secret store.
use crate::secrets::{SecretError, SecretStore};
use russh::keys::ssh_key::{LineEnding, PrivateKey, rand_core::UnwrapErr};
use russh::keys::Algorithm;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyRole { Wake, Suspend, Stats, Actions }

impl KeyRole {
    pub const ALL: [KeyRole; 4] = [Self::Wake, Self::Suspend, Self::Stats, Self::Actions];
    pub fn id(self) -> &'static str {
        match self { Self::Wake => "wake", Self::Suspend => "suspend", Self::Stats => "stats", Self::Actions => "actions" }
    }
    /// Lowercase letters and dashes only: the setup scripts check this shape.
    pub fn comment(self) -> String { format!("homelab-pulse-desktop-{}", self.id()) }
    fn secret_name(self) -> String { format!("key_{}", self.id()) }
}

#[derive(Debug, thiserror::Error)]
pub enum KeyError {
    #[error(transparent)]
    Secret(#[from] SecretError),
    #[error("key error: {0}")]
    Key(String),
}

fn generate(role: KeyRole) -> Result<PrivateKey, KeyError> {
    let mut rng = UnwrapErr(getrandom::SysRng);
    let mut k = PrivateKey::random(&mut rng, Algorithm::Ed25519).map_err(|e| KeyError::Key(e.to_string()))?;
    k.set_comment(role.comment());
    Ok(k)
}

/// The role's private key, generated and stored on first use.
pub fn private_key(store: &dyn SecretStore, role: KeyRole) -> Result<PrivateKey, KeyError> {
    if let Some(bytes) = store.get(&role.secret_name())? {
        return PrivateKey::from_openssh(bytes).map_err(|e| KeyError::Key(e.to_string()));
    }
    let k = generate(role)?;
    let pem = k.to_openssh(LineEnding::LF).map_err(|e| KeyError::Key(e.to_string()))?;
    store.put(&role.secret_name(), pem.as_bytes())?;
    Ok(k)
}

/// `ssh-ed25519 AAAA… homelab-pulse-desktop-<role>`
pub fn public_line(store: &dyn SecretStore, role: KeyRole) -> Result<String, KeyError> {
    private_key(store, role)?.public_key().to_openssh().map_err(|e| KeyError::Key(e.to_string()))
}

/// Throws the pair away and makes a new one (the servers need the new public line).
pub fn regenerate(store: &dyn SecretStore, role: KeyRole) -> Result<String, KeyError> {
    store.delete(&role.secret_name())?;
    public_line(store, role)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemoryStore;

    fn valid_phone_key_shape(line: &str) -> bool {
        let p: Vec<&str> = line.split(' ').collect();
        p.len() == 3 && p[0] == "ssh-ed25519" && p[1].chars().all(|c| c.is_ascii_alphanumeric() || "+/=".contains(c)) && p[2].chars().all(|c| c.is_ascii_lowercase() || c == '-')
    }

    #[test]
    fn public_line_matches_the_setup_script_key_check_and_role_comment() {
        let s = MemoryStore::default();
        let line = public_line(&s, KeyRole::Suspend).unwrap();
        assert!(valid_phone_key_shape(&line), "{line}");
        assert!(line.ends_with(" homelab-pulse-desktop-suspend"));
    }

    #[test]
    fn same_role_keeps_its_key_and_roles_differ() {
        let s = MemoryStore::default();
        let a = public_line(&s, KeyRole::Stats).unwrap();
        assert_eq!(a, public_line(&s, KeyRole::Stats).unwrap());
        assert_ne!(a, public_line(&s, KeyRole::Wake).unwrap());
    }

    #[test]
    fn regenerate_replaces_the_key() {
        let s = MemoryStore::default();
        let a = public_line(&s, KeyRole::Actions).unwrap();
        let b = regenerate(&s, KeyRole::Actions).unwrap();
        assert_ne!(a, b);
        assert_eq!(b, public_line(&s, KeyRole::Actions).unwrap());
    }

    #[test]
    fn locked_secret_service_is_an_error_not_a_plaintext_fallback() {
        assert!(public_line(&MemoryStore::locked(), KeyRole::Wake).is_err());
    }
}
