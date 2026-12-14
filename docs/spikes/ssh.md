# Spike B: russh forced-command exec and TOFU

- `russh 0.66.1` works. It pins `ssh-key =0.7.0-rc.13`, so pulse-core must not depend on `ssh-key` directly: use `russh::keys` (re-export of `ssh_key`, `load_secret_key`, `PrivateKeyWithHashAlg`, `PublicKeyOrCertificate`).
- `client::Handler::check_server_key(&mut self, &PublicKeyOrCertificate)`: match `PublicKey { key, .. }`, `key.fingerprint(Default::default())` gives `SHA256:...`. Returning `Ok(false)` rejects: this is where TOFU compares against the stored key.
- Forced command: client `exec(...)` text is ignored by `restrict,command="..."`; stdout arrives as `ChannelMsg::Data`, exit as `ChannelMsg::ExitStatus`. The phone's wake relay passes the MAC as `SSH_ORIGINAL_COMMAND`, so the exec string carries real data there.
- Harness: `scripts/test-sshd.sh DIR PORT 'forced command'` starts a throwaway user-level sshd (port 22022 used); example `crates/pulse-core/examples/ssh_spike.rs` with `PULSE_SSH_E2E_PORT` and `PULSE_SSH_E2E_DIR`.
