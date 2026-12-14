//! Pulse Desktop core: all logic, no UI.

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_package_version() {
        assert_eq!(super::version(), env!("CARGO_PKG_VERSION"));
    }
}
