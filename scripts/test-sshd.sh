#!/bin/bash
# Throwaway sshd for e2e tests. Usage: scripts/test-sshd.sh DIR PORT 'forced command'
# Writes DIR/{host_key,client_key,authorized_keys,sshd_config,sshd.pid}. Runs sshd in background as the current user.
set -euo pipefail
dir=$1 port=$2 forced=${3:-}
mkdir -p "$dir" && chmod 700 "$dir"
[ -f "$dir/host_key" ] || ssh-keygen -q -t ed25519 -N '' -f "$dir/host_key"
[ -f "$dir/client_key" ] || ssh-keygen -q -t ed25519 -N '' -f "$dir/client_key"
pub=$(cut -d' ' -f1,2 "$dir/client_key.pub")
if [ -n "$forced" ]; then
  printf 'restrict,command="%s" %s\n' "$forced" "$pub" > "$dir/authorized_keys"
else
  printf '%s\n' "$pub" > "$dir/authorized_keys"
fi
chmod 600 "$dir/authorized_keys"
cat > "$dir/sshd_config" <<C
Port $port
ListenAddress 127.0.0.1
HostKey $dir/host_key
AuthorizedKeysFile $dir/authorized_keys
PidFile $dir/sshd.pid
PasswordAuthentication no
KbdInteractiveAuthentication no
UsePAM no
StrictModes no
Subsystem sftp internal-sftp
C
[ -f "$dir/sshd.pid" ] && kill "$(cat "$dir/sshd.pid")" 2>/dev/null || true
/usr/bin/sshd -f "$dir/sshd_config" -E "$dir/sshd.log"
sleep 0.5
echo "sshd up on 127.0.0.1:$port (pid $(cat "$dir/sshd.pid"))"
