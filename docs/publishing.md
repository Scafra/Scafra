# Publishing releases

All 51 published crates share one version, `[workspace.package].version` in the
root `Cargo.toml`. A release is a tag `vX.Y.Z` on a commit of `main`; the
workflow [`publish.yml`](../.github/workflows/publish.yml) does the rest. Nothing
in this document publishes by itself, and no local command below uploads
anything.

## Release steps

1. Set the version in the root `Cargo.toml`, together with every first-party
   dependency requirement, and run `python3 scripts/check-api-policy.py`.
   Merge that change to `main` and let CI and Security finish for the commit.
2. Tag the commit and push the tag:

   ```bash
   git tag v2.0.2
   git push origin v2.0.2
   ```

3. Watch **Actions → Publish to crates.io**. When it is done, the GitHub release
   for the tag has the packages, their sums and the `scafra` command for each
   platform.

## What the publish run does

[`publish.yml`](../.github/workflows/publish.yml) runs in the GitHub environment
`crates-io`, in this order:

1. **The version.** The tag must equal `v` and `[workspace.package].version`;
   otherwise nothing is published.
2. **The compatibility policy.** `python3 scripts/check-api-policy.py` and its
   tests in `scripts/test_api_policy.py`.
3. **CI and Security for this commit.** CI and Security are not run again: the
   run looks up `ci.yml` and `security.yml` for the tagged commit, waits while
   they are still running, and stops the release when neither has passed.
4. **The publish order.** `python3 scripts/arch103-publish-order.py --check`
   compares the two crate lists in the workflow with Cargo's real dependencies;
   for example, `scafra-build` must come before `scafra-macros`.
5. **A staged package check.** `python3 scripts/arch103-package-check.py` packs
   every crate, builds each extracted package against the packages before it in
   a local directory registry, and builds consumers that depend on versions only.
6. **The file lists.** `cargo package --list` for each crate in the list.
7. **`cargo deny check --all-features`** for known vulnerabilities and licences.
8. **The packages.** `cargo package` packs every crate that is published (the
   test crates have `publish = false`), with a CycloneDX list of their parts
   from `scripts/sbom.py` and a `SHA256SUMS` file. Each package gets an
   attestation of the workflow that built it and of its parts.
9. **The upload.** [`scripts/publish-crates.sh`](../scripts/publish-crates.sh)
   publishes the crates in the order of the workflow list:
   - A crate whose version is already on crates.io is skipped, so a run can be
     started again and goes on where it stopped.
   - After each upload it waits until the version is in the crates.io index
     before it publishes the crates that depend on it.
   - When crates.io answers `429 Too Many Requests`, it waits until the time
     crates.io names and tries again, up to 60 times per crate. crates.io lets
     new crates in slowly (about ten an hour when 2.0.0 was released), so a
     release with many new crates takes hours; the job may run for six.
   - `cargo publish` builds each crate before it uploads it. Some crates do not
     build without a database or another feature; they name the features to
     build with in `Cargo.toml`, which does not change the published manifest:

     ```toml
     [package.metadata.scafra]
     verify-features = ["sqlite"]
     ```

10. **The GitHub release.** The packages, the list of parts and the sums are
    added to a new release for the tag. A second job then builds `scafra` for
    Linux (x86_64 and ARM64, musl), macOS (Intel and Apple silicon) and Windows,
    and adds each archive with its sum and an attestation.
    [`scripts/install.sh`](../scripts/install.sh) and
    [`scripts/install.ps1`](../scripts/install.ps1) download these.

## The token

The upload uses one of two tokens:

- **Trusted publishing**, the normal case. The run asks crates.io for a token
  that lasts for minutes (`rust-lang/crates-io-auth-action`). crates.io accepts
  it only from `publish.yml` in the environment `crates-io` of this repository.
- **An owner's token** for a release with new crates, because trusted publishing
  cannot create a crate. An owner stores a crates.io token with the scopes
  `publish-new` and `publish-update` as the secret `CRATES_IO_TOKEN` of the
  environment `crates-io`, and removes it when the release is out. While the
  secret exists, it is used instead of trusted publishing.

For a new crate, add trusted publishing at crates.io after its first version is
out: **Settings → Trusted Publishing**, with this repository, the workflow
`publish.yml` and the environment `crates-io`.

## When a run stops

A run can stop before every crate is out: its time limit, the network, or
crates.io. Every hour the workflow
[`finish-release.yml`](../.github/workflows/finish-release.yml) runs
[`scripts/finish-release.sh`](../scripts/finish-release.sh), which:

1. takes the newest `v*` tag and the crate list of that tag's `publish.yml`;
2. asks crates.io for each crate at that version;
3. when some are missing and the newest publish run for that commit has stopped
   without success, starts its failed jobs again with `gh run rerun --failed`.

The run that starts again still requires CI and Security for the commit, and
skips the crates that are already published. `DRY_RUN=1
scripts/finish-release.sh` only says what it would do. The workflow can also be
started by hand from **Actions → Finish a release**.

## Snapshots

**Actions → Publish to crates.io → Run workflow** asks for a prerelease version
such as `2.1.0-snapshot.1`. The version is written into `Cargo.toml` only inside
the runner, and the branch is not changed. A snapshot gets no GitHub release and
no `scafra` command. Each snapshot needs a new version, because crates.io never
takes the same version twice. Prerelease versions do not satisfy ordinary
requirements, so users ask for one exactly:

```toml
[dependencies]
scafra = { version = "=2.1.0-snapshot.1", default-features = false, features = ["web"] }
```

## Check a release

Each package has a proof of the commit and the workflow that made it, and a list
of its parts in the format CycloneDX. Anyone can check them:

```bash
curl -LO https://static.crates.io/crates/scafra/scafra-2.0.0.crate
gh attestation verify scafra-2.0.0.crate --repo Scafra/Scafra
gh attestation verify scafra-2.0.0.crate --repo Scafra/Scafra \
    --predicate-type https://cyclonedx.org/bom
```

`python3 scripts/sbom.py` makes the same list on your own computer, and with
`--manifest-path` one for an application.

## Package names

The facade is `scafra` and the other crates are `scafra-*`. Applications depend
on the facade and choose features:

```toml
[dependencies]
scafra = { version = "2.0", default-features = false, features = ["web"] }
```

Then import the framework with `use scafra::prelude::*`. The package
`scafra-cli` installs the command `scafra`.

## Check packages before a release

These commands check locally what the publish run checks. None of them
publishes or needs a token.

```bash
python3 scripts/arch103-publish-order.py --check
cargo package --package scafra-web --locked --allow-dirty --list
python3 scripts/arch103-package-check.py /var/tmp/scafra-package-review
```

`cargo package --list` checks which files a package has. The staged check
vendors the external dependencies into a new folder outside the checkout,
builds each extracted package in publish order against the packages before it,
and builds `web` and `standard` consumers with version-only dependencies.
`--offline` needs every locked dependency in the cache. This proves that the
packages resolve and build from a registry, not that crates.io accepts them.

CI also builds isolated consumers for single feature selections with the
declared minimum Rust version, currently 1.94.0, so that workspace feature
unification cannot hide a missing API or an unwanted dependency. See
[modules](modules.md#cli-and-verification).

## Compatibility

The [API stability policy](api-stability.md) describes versions, features, the
minimum Rust version, targets and prereleases. Before a tag, apply the
[maintainer checklist](contributing.md#compatibility-review-checklist), choose
the version from the policy, and write release notes with the changes to API,
configuration, features, dependencies and the minimum Rust version, with
migration examples for anything that breaks. A green build does not waive an
unresolved security issue.
