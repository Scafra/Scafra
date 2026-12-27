#!/usr/bin/env bash
# Code from OpenAPI documents compiles, in Rust and in TypeScript, and the
# client reaches a running application. Needs Node and `tsc`.
set -euo pipefail
repository="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d)"
server=
trap '[ -z "$server" ] || kill "$server" 2>/dev/null || true; rm -rf "$work"' EXIT
scafra="${CHECK_CLI:-}"
if [ -z "$scafra" ]; then
    (cd "$repository" && cargo build --quiet -p scafra-cli)
    scafra="$repository/target/debug/scafra"
fi
old="$repository/crates/scafra-cli/tests/files/old-system.yaml"

# Beside the crates, so the application uses them.
cd "$work"
"$scafra" new shop --kind api --features openapi >/dev/null
cd shop
[ -z "${CARGO_LOCK:-}" ] || cp "$CARGO_LOCK" Cargo.lock
"$scafra" generate from-openapi "$old" --name old_shop
"$scafra" openapi client --language rust --from "$old" --name old-shop-client
cargo build --quiet 2>&1

"$scafra" openapi client --from "$old" --output old.ts
"$scafra" openapi client --output api.ts
cat >use.ts <<'TS'
import { ApiError, createClient } from "./api.js";
import { createClient as createOld, type NewOrder } from "./old.js";

const baseUrl = process.argv[2] ?? "";
const api = createClient({ baseUrl });
const greeting: { message: string } = await api.greeting({ name: "Ada & Bob/ø" });
if (greeting.message !== "Hello, Ada & Bob/ø!") throw new Error(greeting.message);

const order: NewOrder = {
  customerEmail: "ada@example.com",
  lines: [{ id: 1, amount: 2.5, crate: "a", "note-1": null }],
  delivery: { kind: "parcel", to: "Aarhus" },
};
const old = createOld({ baseUrl, headers: { "x-shop": "1" } });
const refused = async (work: Promise<unknown>): Promise<ApiError> => {
  try {
    await work;
  } catch (error) {
    return error as ApiError;
  }
  throw new Error("it was accepted");
};
const status = async (work: Promise<unknown>) => (await refused(work)).status;
const seen = [
  // Every field arrives, and the route is not written yet.
  await status(old.listOrdersPost({ body: order })),
  await status(old.listOrders({ query: { type: "a", state: "in progress" }, headers: { "X-Trace": "1" } })),
  await status(old.signIn({ body: { name: "a&b" } })),
  await status(old.getOrdersOrderIdLinesType({ orderId: "67e55044-10b1-426f-9247-bb680e5fe0c8", type: "x/y" })),
  // The rules of the document are checked.
  await status(old.listOrdersPost({ body: { ...order, lines: [] } })),
  await status(old.listOrders({ query: { type: "" } })),
  await status(old.getOrdersOrderIdLinesType({ orderId: "1", type: "x" })),
];
if (seen.join() !== "501,501,501,501,400,400,400") throw new Error(seen.join());
console.log("the clients reached the application");
TS
echo '{"type":"module"}' >package.json
echo 'declare const process: { argv: string[] };' >node.d.ts
tsc --strict --exactOptionalPropertyTypes --noUncheckedIndexedAccess --target es2022 --module nodenext \
    --lib es2022,dom,dom.iterable --outDir out use.ts node.d.ts

SCAFRA_SERVER_PORT=39182 cargo run --quiet >server.log 2>&1 &
server=$!
for _ in $(seq 100); do
    curl -fsS -o /dev/null http://127.0.0.1:39182/openapi.json 2>/dev/null && break
    sleep 0.2
done
cp package.json out/
node out/use.js http://127.0.0.1:39182 || { cat server.log; exit 1; }
