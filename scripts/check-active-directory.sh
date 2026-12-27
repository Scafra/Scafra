#!/usr/bin/env bash
# Signs in at a real domain controller, with nested groups and encryption.
#
#     sudo scripts/check-active-directory.sh
#
# Needs `samba-ad-dc`, `samba-ad-provision`, `python3-samba` and `openssl`, and
# has to be root because of the ports. It makes the domain `ad.example.com` in
# /tmp/scafra-ad and removes it again. The name `vm.ad.example.com` must be
# this computer, in /etc/hosts.
set -euo pipefail
cd "$(dirname "$0")/.."

place=/tmp/scafra-ad
rm -rf "$place"
mkdir -p "$place"
if ! grep -q 'vm\.ad\.example\.com' /etc/hosts; then
    echo "add this line to /etc/hosts first: 127.0.0.1 vm.ad.example.com" >&2
    exit 1
fi
# Another Python on the path may not have the modules of Samba.
tool() { "${SAMBA_PYTHON:-/usr/bin/python3}" "$(command -v samba-tool)" "$@"; }

tool domain provision --realm=AD.EXAMPLE.COM --domain=AD --host-name=vm \
    --adminpass='Adm1n!pass' --server-role=dc --dns-backend=NONE \
    --targetdir="$place/domain" >"$place/provision.log" 2>&1
settings="$place/domain/etc/smb.conf"
sed -i 's/^\[global\]/[global]\n\tserver services = ldap\n\tbind interfaces only = yes\n\tinterfaces = lo/' "$settings"
at="--configfile=$settings"
tool user create shop 'Serv1ce!pass' "$at"
tool user create ada 'P4ss!word æ' --mail-address=ada@example.com "$at"
tool user create old 'P4ss!word' "$at"
tool user disable old "$at"
tool group add 'Shop staff' "$at"
tool group add 'Night shift' "$at"
tool group addmembers 'Shop staff' 'Night shift' "$at"
tool group addmembers 'Night shift' ada "$at"

tls="$place/domain/private/tls"
mkdir -p "$tls"
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj '/CN=Test authority' \
    -keyout "$place/ca.key" -out "$place/ca.pem" 2>/dev/null
openssl req -newkey rsa:2048 -nodes -subj '/CN=vm.ad.example.com' \
    -keyout "$tls/key.pem" -out "$place/server.csr" 2>/dev/null
openssl x509 -req -in "$place/server.csr" -CA "$place/ca.pem" -CAkey "$place/ca.key" \
    -days 2 -out "$tls/cert.pem" 2>/dev/null \
    -extfile <(printf 'subjectAltName=DNS:vm.ad.example.com\nbasicConstraints=CA:FALSE')
cp "$place/ca.pem" "$tls/ca.pem"
chmod 600 "$tls/key.pem"

samba --foreground --no-process-group --configfile="$settings" >"$place/samba.log" 2>&1 &
server=$!
trap 'kill "$server" 2>/dev/null; wait "$server" 2>/dev/null; rm -rf "$place"' EXIT
for _ in $(seq 60); do
    openssl s_client -connect 127.0.0.1:636 </dev/null >/dev/null 2>&1 && break
    sleep 0.5
done
cargo test --manifest-path tests/company/Cargo.toml -- --ignored a_domain_controller
