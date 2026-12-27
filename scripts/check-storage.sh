#!/usr/bin/env bash
# Keeps files in S3, Azure and Google Cloud, which are RustFS, Azurite and
# fake-gcs-server here. Needs Docker, curl and openssl.
set -euo pipefail
cd "$(dirname "$0")/../tests/toolbox"

names=(scafra-check-s3 scafra-check-azurite scafra-check-gcs)
trap 'docker rm -f "${names[@]}" >/dev/null 2>&1 || true' EXIT
docker rm -f "${names[@]}" >/dev/null 2>&1 || true
export NO_PROXY=127.0.0.1 no_proxy=127.0.0.1
docker run -d --name "${names[0]}" -p 127.0.0.1:59000:9000 \
    -e RUSTFS_ACCESS_KEY=scafra-test -e RUSTFS_SECRET_KEY=only-for-tests rustfs/rustfs:latest /data >/dev/null
docker run -d --name "${names[1]}" -p 127.0.0.1:59010:10000 mcr.microsoft.com/azure-storage/azurite \
    azurite-blob --blobHost 0.0.0.0 --skipApiVersionCheck >/dev/null
docker run -d --name "${names[2]}" -p 127.0.0.1:59011:4443 tustvold/fake-gcs-server \
    -scheme http -backend memory -public-host 127.0.0.1:59011 >/dev/null

# Until it works: the servers need a moment.
again() {
    for _ in $(seq 60); do
        "$@" >/dev/null 2>&1 && return
        sleep 0.5
    done
    "$@"
}
make_azure() {
    # Everybody has this key: it is that of the emulator.
    local key date text signature
    key=$(printf Eby8vdM02xNOcqFlqUwJPLlmEtlCDXJ1OUzFT50uSRZ6IFsuFq2UVErCz4I6tq/K1SZFPTOtr/KBHBeksoGMGw== | base64 -d | od -An -tx1 | tr -d ' \n')
    date=$(LC_ALL=C date -u '+%a, %d %b %Y %H:%M:%S GMT')
    text="PUT\n\n\n\n\n\n\n\n\n\n\n\nx-ms-date:$date\nx-ms-version:2021-08-06\n/devstoreaccount1/devstoreaccount1/scafra-test\nrestype:container"
    signature=$(printf "$text" | openssl dgst -sha256 -mac HMAC -macopt "hexkey:$key" -binary | base64)
    curl -fsS -X PUT -H "x-ms-date: $date" -H 'x-ms-version: 2021-08-06' -H 'Content-Length: 0' -H 'Content-Type:' \
        -H "Authorization: SharedKey devstoreaccount1:$signature" \
        'http://127.0.0.1:59010/devstoreaccount1/scafra-test?restype=container'
}
again curl -fsS -X PUT --aws-sigv4 aws:amz:us-east-1:s3 --user scafra-test:only-for-tests http://127.0.0.1:59000/scafra-test
again make_azure
again curl -fsS -X POST -H 'content-type: application/json' -d '{"name":"scafra-test"}' http://127.0.0.1:59011/storage/v1/b

cargo test files_ -- --include-ignored
