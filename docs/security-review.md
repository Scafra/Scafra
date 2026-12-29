# The review before 2.0

On 25 December 2026 the code that a stranger can reach was read line by line, by
the same hands that wrote it. **This is not an independent review.** Nobody from
outside has read the code yet, and that is still needed before Scafra should
guard something that matters. The [threat model](threat-model.md) says what
Scafra protects against, and [`SECURITY.md`](../SECURITY.md) how to report a
weakness.

## What was read

Tokens and keys (JWT, JWKS, API keys, passkeys, codes from a phone, OpenID
Connect), passwords, sessions and requests from other sites, limits for rate, size
and time, connections, uploads and downloads, signed links, calls to addresses
that others wrote, the proxy to an old system, web sockets and channels, GraphQL,
MCP, mail, lists with filters from the address, the operational endpoints and the
Dev UI.

## What was wrong

All of it is corrected in rc.2, and each has a test. The first is the most
serious.

| Where | What could happen | Now |
| --- | --- | --- |
| JWT | A token without `iss` or `aud` was accepted, although the configuration names an issuer or audiences. Another application of the same provider could have such a token. An `nbf` that is no number was ignored. | The token must have what the configuration names. |
| `Passwords` | A client that closed the connection early gave its place away while its hash was still being made. Many such calls could use all memory. | The place is taken until the hash is done. |
| `#[limits(rate, by = ip)]` | One IPv6 connection has 2^64 addresses, and each was counted by itself. | The first 64 bits are counted as one client. |
| `#[idempotent]` without Redis | 10,000 answers of 1 MB each could be kept in memory. | At most 64 MB. Without room, a call gets 503 before it has done anything. |
| `scafra-proxy` | `/../admin` reached pages of the old system outside the path in `proxy.url`. | 404. |
| `scafra-proxy` | `X-Real-IP`, `X-Original-URL` and others from the client reached the old system, which may believe them. | They are removed. |

In rc.1 a limit by user also counted two tenants' users with the same name as one.

## What to know

These are not mistakes, but an application has to be made with them in mind.

- One client can open all connections that `server.max_connections` allows. A
  proxy in front, such as nginx or the balancer of a cloud, should limit how many
  one address may have. Over the limit the others get `503` (or, with TLS, are
  closed) until connections are closed again; answering them is bounded by
  `server.max_overflow_connections` and `server.overflow_timeout_seconds`.
- `Sessions` and API keys find a user by name. With several tenants, use names that
  are different in all of them, such as a number or a mail address.
- An `Idempotency-Key` of somebody who is not signed in is shared by all who are not.
  It must be long and random, such as a UUID.
- Never use the file name of an upload as a path. `Part::file_name` says so too.
- `PublicWeb` reaches every port of every public address. Set
  `outbound.allowed_hosts` when you know where the calls should go.

## How to look for the rest

`cargo deny` and `cargo audit` look for known weaknesses in packages, `fuzz/` tries
random input, and no crate of Scafra has `unsafe` code of its own. None of that
finds a rule for access that is wrong, which is why people have to look.
