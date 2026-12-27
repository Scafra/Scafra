# Security

## Report a vulnerability

Do not open an issue. Report it privately at
<https://github.com/Scafra/Scafra/security/advisories/new>. Only the maintainers
can read it there.

Write what an attacker can do, which version and features you use, and how to
see it. A small program or a request is enough. You do not need a fix.

| When | What happens |
| --- | --- |
| Within three working days | somebody answers, and says whether it can be repeated |
| Within two weeks | you hear how serious it is, and when a fix is expected |
| When the fix is ready | a release, an advisory at GitHub and in the RustSec database, and your name if you want it |

Please do not tell others before the release. If there is none after 90 days,
you may.

## Versions with fixes

| Version | Fixes for security |
| --- | --- |
| 2.x | the newest minor version |
| 0.1 | none; see [upgrading](docs/upgrading.md) |

## What is checked

- No crate has `unsafe` code. The command `scafra` makes one call to Windows with
  it, to never replace a folder.
- Known vulnerabilities and licences of all dependencies, each day and with each
  change: [`deny.toml`](deny.toml).
- The configuration, routes, tokens and forms are fuzzed: [`fuzz`](fuzz).
- [The threat model](docs/threat-model.md) says for each module what an attacker
  could try, what stops it, and what is left to the application.
- A release has a list of its parts (SBOM) and a proof of which commit it was
  built from. [Publishing](docs/publishing.md#check-a-release) shows how to check
  it.

Nobody outside the project has reviewed Scafra 2.0 yet. [Our own
review](docs/security-review.md) says what we read and what was wrong.
