#!/usr/bin/env bash
# Reads settings from Vault, and from emulators of AWS Secrets Manager, the
# Parameter Store, Azure Key Vault and Google Secret Manager. Needs Docker, curl,
# openssl and python3.
set -euo pipefail
cd "$(dirname "$0")/../tests/settings"

vault=scafra-check-vault
aws=scafra-check-aws
azure=scafra-check-azure
google=scafra-check-google
metadata=
trap '[ -z "$metadata" ] || kill "$metadata"; docker rm -f "$vault" "$aws" "$azure" "$google" >/dev/null 2>&1 || true' EXIT
docker rm -f "$vault" "$aws" "$azure" "$google" >/dev/null 2>&1 || true
docker run -d --name "$vault" -p 127.0.0.1::8200 \
    -e VAULT_DEV_ROOT_TOKEN_ID=only-for-tests hashicorp/vault:1.20 >/dev/null
docker run -d --name "$aws" -p 127.0.0.1::5000 motoserver/moto:latest >/dev/null
docker run -d --name "$azure" -p 127.0.0.1:59443:8443 -p 127.0.0.1:59080:8080 \
    -e LOWKEY_ARGS="--server.port=8443 --LOWKEY_VAULT_RELAXED_PORTS=true" \
    nagyesta/lowkey-vault:7.1.32 >/dev/null
docker run -d --name "$google" -p 127.0.0.1::4588 floci/floci-gcp:0.16.0 >/dev/null
export VAULT_ADDR="http://$(docker port "$vault" 8200/tcp | head -1)"
export AWS_ENDPOINT_URL="http://$(docker port "$aws" 5000/tcp | head -1)"
export AWS_REGION=eu-north-1 AWS_ACCESS_KEY_ID=test AWS_SECRET_ACCESS_KEY=test
export NO_PROXY=127.0.0.1,localhost no_proxy=127.0.0.1,localhost

wait_for() {
    for _ in $(seq 60); do
        curl -fsS -o /dev/null "$1" 2>/dev/null && return
        sleep 0.5
    done
    echo "$1 does not answer" >&2
    exit 1
}
wait_for "$VAULT_ADDR/v1/sys/health"
wait_for "$AWS_ENDPOINT_URL/moto-api/"

put_in_vault() {
    curl -fsS -o /dev/null -H 'X-Vault-Token: only-for-tests' -d "$1" \
        "$VAULT_ADDR/v1/secret/data/shop"
}
ask_aws() {
    curl -fsS -o /dev/null --aws-sigv4 "aws:amz:$AWS_REGION:$1" --user test:test \
        -H 'Content-Type: application/x-amz-json-1.1' -H "X-Amz-Target: $2" -d "$3" \
        "$AWS_ENDPOINT_URL/"
}
put_in_vault '{"data":{"shop.name":"from Vault","shop":{"password":"hunter2"}}}'
ask_aws secretsmanager secretsmanager.CreateSecret \
    '{"Name":"shop","ClientRequestToken":"0123456789012345678901234567890123","SecretString":"{\"shop.password\":\"from AWS\"}"}'
for number in $(seq 12); do
    ask_aws ssm AmazonSSM.PutParameter \
        "{\"Name\":\"/shop/test/other/n$number\",\"Value\":\"x\",\"Type\":\"String\"}"
done
ask_aws ssm AmazonSSM.PutParameter \
    '{"Name":"/shop/test/shop/limit","Value":"42","Type":"SecureString"}'

echo "== the file alone"
cargo test --quiet
echo "== Vault"
VAULT_TOKEN=only-for-tests SCAFRA_CONFIG_IMPORT=vault:secret/data/shop \
    EXPECTED="from Vault 1 hunter2" cargo test --quiet
echo "== AWS wins over Vault, because it is later"
VAULT_TOKEN=only-for-tests \
    SCAFRA_CONFIG_IMPORT=vault:secret/data/shop,aws-parameters:/shop/test,aws-secret:shop \
    EXPECTED="from Vault 42 from AWS" cargo test --quiet
echo "== Azure Key Vault, with a managed identity"
azure_url=https://localhost:59443
azure_login=http://127.0.0.1:59080
wait_for "$azure_login/ping"
folder=$(mktemp -d)
openssl s_client -connect 127.0.0.1:59443 </dev/null 2>/dev/null | openssl x509 >"$folder/azure.pem"
put_at_azure() {
    curl -fsS --cacert "$folder/azure.pem" -o /dev/null -X PUT -H 'Authorization: Bearer test' -H 'Content-Type: application/json' \
        -d "$2" "$azure_url/secrets/$1?api-version=7.4"
}
put_at_azure shop--name '{"value":"from Azure"}'
put_at_azure shop--password '{"value":"hunter3"}'
put_at_azure shop--limit '{"value":"13","attributes":{"enabled":false}}'
for number in $(seq 30); do put_at_azure "other--n$number" '{"value":"x"}'; done
AZURE_KEYVAULT_URL=$azure_url AZURE_KEYVAULT_CACERT=$folder/azure.pem SCAFRA_CONFIG_IMPORT=azure-secrets:shop \
    IDENTITY_ENDPOINT=$azure_login/metadata/identity/oauth2/token IDENTITY_HEADER=test \
    EXPECTED="from Azure 1 hunter3" cargo test --quiet

echo "== Google Secret Manager, as the account of the machine and with a key"
google_url="http://$(docker port "$google" 4588/tcp | head -1)"
openssl genpkey -quiet -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out "$folder/key.pem"
openssl pkey -in "$folder/key.pem" -pubout -out "$folder/public.pem"
python3 ../../scripts/fake-google-login.py 59082 "$folder/public.pem" &
metadata=$!
wait_for http://127.0.0.1:59082/
python3 - "$folder" <<'PYTHON'
import json, sys
key = {"type": "service_account", "client_email": "shop@test", "private_key_id": "1",
       "private_key": open(sys.argv[1] + "/key.pem").read(), "token_uri": "http://127.0.0.1:59082/token"}
json.dump(key, open(sys.argv[1] + "/account.json", "w"))
PYTHON
for _ in $(seq 60); do
    curl -fsS -o /dev/null -X POST -H 'Content-Type: application/json' -d '{"replication":{"automatic":{}}}' \
        "$google_url/v1/projects/test/secrets?secretId=shop" 2>/dev/null && break
    sleep 0.5
done
data=$(printf '{"shop":{"name":"from Google","password":"hunter4"}}' | base64 -w0)
curl -fsS -o /dev/null -X POST -H 'Content-Type: application/json' -d "{\"payload\":{\"data\":\"$data\"}}" \
    "$google_url/v1/projects/test/secrets/shop:addVersion"
export GOOGLE_SECRET_MANAGER_URL=$google_url EXPECTED="from Google 1 hunter4"
GCE_METADATA_HOST=127.0.0.1:59082 SCAFRA_CONFIG_IMPORT=google-secret:test/shop cargo test --quiet
GOOGLE_APPLICATION_CREDENTIALS=$folder/account.json \
    SCAFRA_CONFIG_IMPORT=google-secret:test/shop/1 cargo test --quiet
rm -r "$folder"

echo "== a wrong token stops the start, and is not shown"
if VAULT_TOKEN=wrong-token SCAFRA_CONFIG_IMPORT=vault:secret/data/shop \
    cargo test --quiet >/tmp/scafra-config.log 2>&1; then
    echo "it started" >&2
    exit 1
fi
grep -q 'does not let this token read it' /tmp/scafra-config.log
! grep -q 'wrong-token' /tmp/scafra-config.log
echo "all settings arrived"
