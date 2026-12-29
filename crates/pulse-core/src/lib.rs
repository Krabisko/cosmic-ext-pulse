//! Pulse Desktop core: all logic, no UI.

pub mod actions;
pub mod api;
pub mod alerts;
pub mod backup;
pub mod client;
pub mod connectors;
pub mod db;
pub mod discover;
pub mod engine;
pub mod history;
pub mod ipc;
pub mod http;
pub mod model;
pub mod phone_backup;
pub mod reach;
pub mod route;
pub mod scripts;
pub mod secrets;
pub mod services;
pub mod ssh;
pub mod stats;
pub mod wake;

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
pub use zbus;

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_package_version() {
        assert_eq!(super::version(), env!("CARGO_PKG_VERSION"));
    }
}
