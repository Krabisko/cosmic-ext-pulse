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

/// The desktop's Secret Service (KWallet or GNOME Keyring). Locked or missing service gives `SecretError::Locked`; nothing is written elsewhere.
pub struct SecretService;

const APP_ATTR: (&str, &str) = ("application", "com.krabisko.PulseDesktop");

fn run<T: Send + 'static>(f: impl std::future::Future<Output = Result<T, SecretError>> + Send + 'static) -> Result<T, SecretError> {
    // A fresh runtime on its own thread, so this works from sync code and from inside another runtime.
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| SecretError::Other(e.to_string()))?.block_on(f)
    })
    .join()
    .map_err(|_| SecretError::Other("secret service thread panicked".into()))?
}

async fn collection() -> Result<oo7::dbus::Collection, SecretError> {
    let svc = oo7::dbus::Service::new().await.map_err(|_| SecretError::Locked)?;
    let c = svc.default_collection().await.map_err(|_| SecretError::Locked)?;
    if c.is_locked().await.unwrap_or(true) {
        c.unlock(None).await.map_err(|_| SecretError::Locked)?;
    }
    Ok(c)
}

fn attrs(name: &str) -> std::collections::HashMap<String, String> {
    [(APP_ATTR.0.to_string(), APP_ATTR.1.to_string()), ("name".to_string(), name.to_string())].into()
}

impl SecretStore for SecretService {
    fn get(&self, name: &str) -> Result<Option<Vec<u8>>, SecretError> {
        let a = attrs(name);
        run(async move {
            let items = collection().await?.search_items(&a).await.map_err(|e| SecretError::Other(e.to_string()))?;
            match items.first() {
                None => Ok(None),
                Some(i) => Ok(Some(i.secret().await.map_err(|e| SecretError::Other(e.to_string()))?.as_bytes().to_vec())),
            }
        })
    }

    fn put(&self, name: &str, value: &[u8]) -> Result<(), SecretError> {
        let (a, v, label) = (attrs(name), value.to_vec(), format!("Pulse Desktop: {name}"));
        run(async move {
            collection().await?.create_item(&label, &a, oo7::Secret::blob(v), true, None).await.map(|_| ()).map_err(|e| SecretError::Other(e.to_string()))
        })
    }

    fn delete(&self, name: &str) -> Result<(), SecretError> {
        let a = attrs(name);
        run(async move {
            for i in collection().await?.search_items(&a).await.map_err(|e| SecretError::Other(e.to_string()))? {
                i.delete(None).await.map_err(|e| SecretError::Other(e.to_string()))?;
            }
            Ok(())
        })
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

    /// Needs a running, unlocked Secret Service: `cargo test -- --ignored secret_service`.
    #[test]
    #[ignore]
    fn secret_service_round_trip() {
        let s = SecretService;
        s.put("pulse-test", b"s3cr3t").unwrap();
        assert_eq!(s.get("pulse-test").unwrap().as_deref(), Some(&b"s3cr3t"[..]));
        s.delete("pulse-test").unwrap();
        assert_eq!(s.get("pulse-test").unwrap(), None);
    }

    #[test]
    fn locked_store_reports_locked_and_never_stores() {
        let s = MemoryStore::locked();
        assert!(matches!(s.put("a", b"x"), Err(SecretError::Locked)));
        assert!(matches!(s.get("a"), Err(SecretError::Locked)));
    }
}
