# Scafra documentation

`python3 scripts/build-docs.py` makes a website of these pages and of the
reference of every type, function and attribute, with a search field. It is
written to `target/site/`. In a project of your own, `cargo doc --open` shows the
reference of Scafra beside that of your code.

## Begin

- [Getting started](getting-started.md): the first application, in ten minutes.
- [Guide](guide.md): every feature with a short example.
- [From other frameworks](guides/README.md): the same application in Spring Boot,
  ASP.NET Core, Laravel, Symfony and Scafra.
- [Catalogue](catalogue.md): what `scafra add` can add.
- [Generated code](generated-code.md): what `scafra new` and the attributes write.

## Look up

- [Settings](configuration-reference.md): every key, its default and its limits.
- [llms.txt](llms.txt): where an AI agent finds all of this. Each new project has
  an `AGENTS.md` that points to it.
- [Where settings come from](configuration.md): files, profiles, the environment.
- [Security](security.md): logins, tokens, roles.
- [Error codes](error-codes.md): what `SCF0101` and the others mean.
- [Errors in answers](http-errors.md): what a client gets when something fails.
- [Application reference](application-reference.md): the command, the folders and
  the log in detail.
- [The dependency graph](guides/dependency-graph.md) and
  [the life of a resource](guides/resource-lifecycle.md).

## Operate and move

- [Upgrading](upgrading.md): from 0.1 to 2.0, step by step.
- [What stays the same](api-stability.md): versions, features and platforms.
- [Performance](performance.md): what was measured, and how.
- [Threat model](threat-model.md): what an attacker could try, and what stops it.
- [Our own review](security-review.md): what was read, and what was wrong.

## Work on Scafra

- [Architecture](architecture.md), [crates and features](modules.md),
  [contributing](contributing.md) and [publishing](publishing.md).
- [`architecture/`](architecture) has the decisions and reviews that were written
  along the way. They describe the state when they were written.
