//! Secret storage. Tokens and private keys never touch disk in plaintext: the real store is the Secret Service.
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("the secret store is locked or unavailable")]
    Locked,
    #[error("secret store error: {0}")]
    Other(String),
}

pub trait SecretStore: Send + Sync {
    fn get(&self, name: &str) -> Result<Option<Vec<u8>>, SecretError>;
    fn put(&self, name: &str, value: &[u8]) -> Result<(), SecretError>;
    fn delete(&self, name: &str) -> Result<(), SecretError>;
}

/// In-memory store for tests. `locked()` fails every call like a locked Secret Service.
#[derive(Default)]
pub struct MemoryStore {
    map: Mutex<HashMap<String, Vec<u8>>>,
    locked: bool,
}

impl MemoryStore {
    pub fn locked() -> Self {
        Self { locked: true, ..Self::default() }
    }
    fn check(&self) -> Result<(), SecretError> {
        if self.locked { Err(SecretError::Locked) } else { Ok(()) }
    }
}

impl SecretStore for MemoryStore {
    fn get(&self, name: &str) -> Result<Option<Vec<u8>>, SecretError> {
        self.check()?;
        Ok(self.map.lock().unwrap().get(name).cloned())
    }
    fn put(&self, name: &str, value: &[u8]) -> Result<(), SecretError> {
        self.check()?;
        self.map.lock().unwrap().insert(name.into(), value.to_vec());
        Ok(())
    }
    fn delete(&self, name: &str) -> Result<(), SecretError> {
        self.check()?;
        self.map.lock().unwrap().remove(name);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_store_round_trip_and_delete() {
        let s = MemoryStore::default();
        assert_eq!(s.get("a").unwrap(), None);
        s.put("a", b"secret").unwrap();
        assert_eq!(s.get("a").unwrap().as_deref(), Some(&b"secret"[..]));
        s.put("a", b"new").unwrap();
        assert_eq!(s.get("a").unwrap().as_deref(), Some(&b"new"[..]));
        s.delete("a").unwrap();
        assert_eq!(s.get("a").unwrap(), None);
    }

    #[test]
    fn locked_store_reports_locked_and_never_stores() {
        let s = MemoryStore::locked();
        assert!(matches!(s.put("a", b"x"), Err(SecretError::Locked)));
        assert!(matches!(s.get("a"), Err(SecretError::Locked)));
    }
}
