# Threat model

What an attacker could try against an application with Scafra, module by module:
what stops it, and what is left to the application. Report a hole as
[SECURITY.md](../SECURITY.md) says.

The people of the project wrote this. Nobody outside it has reviewed it yet.

## Who is trusted

| | Trusted | Why |
| --- | --- | --- |
| The source code, `Cargo.lock` and the build | yes | whoever changes them has already won; see [the supply chain](#the-supply-chain) |
| Files with settings, and variables of the environment | yes | they are written by whoever runs the application, but a wrong one must not be read as another setting |
| Requests: address, headers, body, sockets | no | |
| `X-Forwarded-For` and the like | only from `server.trusted_proxies` | anyone can write a header |
| The answers of other services, and messages from a broker | the sender is, the content is not | they are parsed with limits, and validated like a body |
| Addresses that a user wrote, such as a webhook | no | see [clients](#clients-and-webhooks-scafra-client-scafra-notifications) |
| The database | yes | whoever writes to it can write a user. Secrets in it are fingerprints, so reading it is not enough to sign in |

## What is true everywhere

- **No `unsafe` code** in Scafra. Memory errors would have to come from a dependency.
- **No cryptography of its own.** Passwords use `argon2`, tokens `jsonwebtoken` with
  AWS-LC, TLS `rustls`, passkeys `webauthn-rs`, and OpenID Connect `openidconnect`.
- **A check that cannot be made refuses.** A route that asks for a role in an
  application without a login does not start. A key server that does not answer
  gives 401, and a rule with an error gives 500: never access.
- **What is unsafe stops in production.** Short or known secrets, `*` in CORS
  with cookies, a cookie without HTTPS, logins in memory and an open Dev UI are
  errors at startup with the profile `production`.
- **Secrets are not shown** in logs, `Debug`, reports or error messages.
- **Errors say little.** The answer has a code and a request id. The cause is in
  the log.

## HTTP: `scafra-web`

| Attack | What stops it | Left to the application |
| --- | --- | --- |
| Slow or endless requests | limits for headers (10 s, 32 kB, 100 fields), bodies (1 MB), time (30 s), silence (60 s) and connections (10000; over it `503`, at most 128 at once for 1 s each) | raise them on the one route that needs it, with `#[limits]` |
| Many requests from one address | `server.rate_limit` and `#[limits(rate)]` | neither is on by itself. Put a rate on every login |
| Requests that two servers read in two ways (smuggling) | HTTP/1 and HTTP/2 use `hyper`. HTTP/3 refuses headers about the connection and a wrong length | HTTP/3 is an experiment, with a library before 1.0 |
| A request in the first packet of QUIC that is sent again | it is never accepted there | |
| An address that a router and a guard read differently | the guard is part of the handler and does not read the address. The target `routes` of the fuzzer looks for a way past it | routes added to Axum by hand need `guard_axum_router` |
| A false address of the client | headers are believed only from `server.trusted_proxies` | name your proxy, and only that |
| Script in a page | templates escape every value; `Content-Security-Policy`, `X-Frame-Options` and `nosniff` are set | a policy for your own scripts. `\|safe` in a template turns escaping off |
| Another site that calls the API | CORS is closed | list exact origins |
| The name of an uploaded file as a path or a header | names in `Content-Disposition` are cleaned. The target `forms` looks for a way around it | never use a name from a client as a path; `Storage` makes its own |
| Compression that reveals a secret (BREACH) | cookies are `SameSite` | do not put a secret and text from a request in the same compressed page |
| A repeated payment | `#[idempotent]` remembers the answer for a key, a user and a tenant | put it on what must not happen twice |

## Logins: `scafra-security`, `scafra-session`, `scafra-keys`, `scafra-security-oidc`, `scafra-security-ldap`, `scafra-security-saml`

| Attack | What stops it | Left to the application |
| --- | --- | --- |
| Guessing passwords | Argon2id with 19 MB for each guess | `#[limits(rate)]` on the login, and a second factor |
| Finding out who has an account | `Passwords::verify` takes the same time for a user that does not exist | the same text for a wrong name and a wrong password |
| A forged token: `alg: none`, another algorithm, another key | the kind of key decides the algorithm, never the token. The target `tokens` tries it | `issuer_uri` and `audiences`, so that a token for another application is refused |
| Many tokens with unknown keys, to overload the key server | one question at a time, and a pause of 30 s | |
| A stolen table of sessions, API keys or links | it has fingerprints of random secrets, not the secrets | |
| A session from before the login (fixation) | `Session::login` gives the browser a new secret | call `renew` when a user gets more access |
| A form on another site (CSRF) | requests that change something need `Sec-Fetch-Site` or `Origin` from the application itself when they have the cookie, and the cookie is `__Host-`, `HttpOnly` and `SameSite=Lax` | a `GET` must not change anything |
| A stolen cookie | it ends after 30 minutes without use and 12 hours at most | `Sessions::end_all` when a password is changed |
| A link that leads to another site after the login | `next` must be a page of the application | use `is_own_page` for addresses of your own |
| A stolen code from the identity provider | PKCE, `state` and `nonce`, bound to the browser that began | |
| A name such as `*)(uid=*` at a login with LDAP | every character with a meaning in a filter is escaped, and exactly one entry must be found | |
| An empty password at a directory that accepts it | it is refused before the directory is asked | |
| Reading passwords on the way to the directory | `ldaps://` or `start_tls` is needed | give the account in `bind_dn` the right to read only |
| A certificate of a service that may not do this | a certificate is a login only when its name is in `security.certificates`; the one that signed it is not enough | an authority that signs for your services only |
| A page that uses the certificate in a browser (CSRF) | a certificate is no login for a request from another site | |
| A token that was checked once and is no longer good | what is remembered is the signature; the time is checked for each request, and a key that was withdrawn ends what it signed | `security.jwt.remember: 0` checks everything each time |
| A SAML answer with a signed part and another part that is used | everything is read from the bytes that were signed, and a key in the answer counts for nothing | |
| A stolen SAML answer, or one for another application | it must answer a login that the same browser began, once, with our name and address | end the login at the provider too, because there is no single logout |
| XML that reads files or fills the memory | a document with a DTD is refused | |
| Reuse of a code from a phone | `verify` answers with the step, and an older step is refused | save the step |
| An API key that can do more than its owner | a key has scopes and no roles, and ends within `max_days` | compare the scopes with what the user may do before a key is made |

## Data: `scafra-data`, `scafra-data-seaorm`

| Attack | What stops it | Left to the application |
| --- | --- | --- |
| SQL in a value | values are always parameters; `#[query]` takes only text that is known when building | SQL that you put together yourself through SQLx |
| Sorting or searching by a column that should not be seen | only fields with `#[search]` | choose them |
| Rows of another customer | `Crud` adds the customer to each statement, `#[query]` does not compile without `:tenant`, and work without a customer is an error | `Tenant::without`, SQL through SQLx, and SeaORM see every row |
| Half a change after an error | a transaction is rolled back on an error, a panic and a request that is given up | |
| A connection that still has the state of the last request | a connection is passed on only after a statement that succeeded, outside a transaction. Connections for customers with a schema of their own are reset | `SET` on a connection from `Db::acquire` stays on it |
| Too many connections | the pool has an end, and a wait of 5 s | |

## Pages and files: `scafra-views`, `scafra-storage`, `scafra-channels`

| Attack | What stops it | Left to the application |
| --- | --- | --- |
| `../` in the name of a file | names are parsed, and cannot leave the place of the storage | |
| A guessed link to a file | links are signed and end | a short time, and no link in a log |
| A page with script as an uploaded picture | a `Download` with a name is an attachment, and `nosniff` is on every answer | give downloads a name, and check the content before you show a file to others |
| Messages for somebody else | a channel without a rule cannot be followed, and `me` is always the user who asks | the rule |
| A socket opened by another site | the origin must be the application, or in `server.cors.allowed_origins` | |
| A socket or a stream that outlives its login | it ends when the token, the session or the API key runs out (`server.login_expiry`), and nobody is `CurrentUser::current()` after then | a logout elsewhere, a revoked API key or changed roles do not end it before then |
| A client that reads slowly | it loses messages, and the server does not keep them | |

## Clients and webhooks: `scafra-client`, `scafra-notifications`

| Attack | What stops it | Left to the application |
| --- | --- | --- |
| An address that leads into the network (SSRF) | `PublicWeb` checks the address that the connection goes to, also after a redirect and a change in DNS | use `PublicWeb`, not `#[http_client]`, for addresses that a user wrote |
| An endless answer | a largest size and a time | |
| A token sent to another service | each client has its own login, and it does not follow a redirect | |
| A false webhook | ours are signed as Standard Webhooks, with a time | check the signature of those that you receive |

## Between services: `scafra-messaging`, `scafra-grpc`, `scafra-proxy`, `scafra-redis`, `scafra-cache`

| Attack | What stops it | Left to the application |
| --- | --- | --- |
| A message that cannot be read | it is put aside after a few attempts, and the others go on | look at the refused messages in the reports |
| The same message twice | the inbox knows it, in the same transaction as the work | |
| A CloudEvent with the id of another | the id counts together with the source | |
| A message from somebody else in the broker | nothing: the broker decides who may send | logins and rights in the broker |
| A caller that says who the user is, through the proxy | `X-Forwarded-User-Token` from a client is removed, and ours is signed for one minute | the old system has to check it |
| The cached answer of another user or customer | the tenant is part of every key | name the user in `key` when the answer depends on them |

## Agents, language models and GraphQL: `scafra-mcp`, `scafra-ai`, `scafra-graphql`

| Attack | What stops it | Left to the application |
| --- | --- | --- |
| A web page that calls the tools of an application on the computer of its visitor | `/mcp` only takes origins that are configured | |
| An agent that is talked into something harmful | a tool runs as the user, with the same roles, rules and audit log | mark tools as `destructive`, and let a person confirm |
| A text that tells the model to do something else (prompt injection) | a model is offered only tools that change nothing, and only those that the user may call | leave `allow` out when strangers have written a part of the prompt, and treat the answer as text from a stranger |
| Documents of another customer in an answer | the tenant is part of every search | a collection for each group of readers |
| Prompts that cost a fortune | limits for length, time, steps and calls at the same time | `#[limits(rate)]` on the route, and a budget at the provider |
| Personal data in the log or the traces | prompts and answers are never written there | the provider gets what is in the prompt |
| A query that asks for too much | depth 15, complexity 500, and the limits of a route | a higher `complexity` for fields that cost much |
| Reading the whole schema | it is the same for everybody, and has no data | |

## Running it: `scafra-admin`, `scafra-flags`, `scafra-actuator`, `scafra-telemetry`, `scafra-config`, `scafra-jobs`

| Attack | What stops it | Left to the application |
| --- | --- | --- |
| Reports for everybody | only health is open. The rest needs the role `admin`, or a port of its own | do not open that port to the internet |
| Administration pages for everybody | they do not start without `security.enabled`, and need the role `admin`. A form from another site is refused | give the role to few people, with a second factor |
| Password hashes on an administration page | fields whose name has `password`, `secret`, `token` or `hash` are left out | `hide` for other fields |
| Secrets in reports, traces and logs | settings with secrets are hidden, and SQL is written without its values | what you log yourself |
| Lines that look like another line in the log | the production format is JSON, which escapes line breaks | |
| A setting with a typing mistake, such as `secuirty.enabled` | it stops the start | |
| Two instances that do the same job | a lock in the database or Redis | |

## While developing: `scafra-devui`, `scafra-dev`, `scafra-cli`, `scafra-bootui`

| Attack | What stops it | Left to the application |
| --- | --- | --- |
| A web page that reads the Dev UI, also through a DNS name of its own | the pages answer only this computer under its own names, and an action needs a header that a form cannot send | |
| The Dev UI in production | it is not in a release build | build with `--release` |
| A dependency that runs code while building | the same as for every Rust project | `cargo deny`, and few dependencies |
| `scafra add` or `import` that overwrites work | files are written once, and nothing is replaced | |

## The supply chain

| Attack | What stops it |
| --- | --- |
| A dependency with a known hole | `cargo audit` and `cargo deny` each day. A hole stops the build |
| A dependency from an unknown place | only crates.io is allowed in `deny.toml` |
| A stolen key for crates.io | there is none: the release asks crates.io for one that lasts for minutes |
| A release that was not built from the source | each package has a proof of its commit and workflow, and a list of its parts |

## What is known to be open

- Nobody outside the project has reviewed version 2.0.
- `cargo audit` cannot see a hole that nobody has reported.
- The time that a comparison in the database takes is not constant. Secrets are
  looked up by their fingerprint, so the time says nothing about the secret.
