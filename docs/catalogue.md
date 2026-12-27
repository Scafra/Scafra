# Catalogue

What `scafra add <name>` can add to an application. `scafra catalog` shows the
same list: both are written from the command itself.

| Name | What it adds | Crate |
|---|---|---|
| `postgres` | A PostgreSQL database | `scafra` |
| `mysql` | A MySQL or MariaDB database | `scafra` |
| `sqlite` | A database in a file | `scafra` |
| `openapi` | The API description and a page to try it | `scafra` |
| `security` | Routes are closed until you open them | `scafra` |
| `jwks` | Sign-in with tokens from an identity provider | `scafra` |
| `actuator` | Health, information and metrics | `scafra` |
| `redis` | Redis or Valkey | `scafra-redis` |
| `sessions` | Logins in a cookie | `scafra-session` |
| `accounts` | Users with a password, and codes from a phone | `scafra` |
| `oidc` | Login at an identity provider | `scafra-security-oidc` |
| `ldap` | Login with a company account in Active Directory or LDAP | `scafra-security-ldap` |
| `saml` | Login at a company with SAML 2.0 | `scafra-security-saml` |
| `views` | Pages of HTML, forms and HTMX | `scafra-views` |
| `mail` | Mail | `scafra-mail` |
| `telemetry` | Logs, metrics and traces to an OpenTelemetry collector | `scafra` |
| `devui` | Pages that show what the application does, while you develop | `scafra` |
| `admin` | Pages for people who look after the data and the jobs | `scafra-admin` |
| `jobs` | Work by the clock, with `#[scheduled]` | `scafra` |
| `batch` | Large runs that go on where they stopped | `scafra-batch` |
| `flags` | Switches that change while the application runs | `scafra-flags` |
| `chrono` | Columns and fields with dates and times | `scafra` |
| `uuid` | Columns and fields with UUIDs | `scafra` |
| `client` | Clients for other services, written as a trait | `scafra-client` |
| `cache` | The results of functions are remembered | `scafra-cache` |
| `messaging` | Messages between services | `scafra-messaging` |
| `kafka` | Messages through Apache Kafka | `scafra-messaging-kafka` |
| `nats` | Messages through NATS JetStream | `scafra-messaging-nats` |
| `rabbitmq` | Messages through RabbitMQ | `scafra-messaging-amqp` |
| `seaorm` | Entities of SeaORM beside repositories | `scafra-data-seaorm` |
| `api-keys` | API keys for programs | `scafra-keys` |
| `passkeys` | Logins without a password | `scafra-keys` |
| `storage` | Files on disk, in S3, Azure and Google Cloud | `scafra-storage` |
| `grpc` | gRPC services and clients | `scafra-grpc` |
| `channels` | Live messages to the right users | `scafra-channels` |
| `notifications` | One message by mail, inbox, webhook and live | `scafra-notifications` |
| `proxy` | The application in front of an old system | `scafra-proxy` |
| `graphql` | GraphQL | `scafra-graphql` |
| `languages` | Pages, mail and errors in the language of the reader | `scafra-languages` |
| `mcp` | Functions that AI agents can call | `scafra-mcp` |
| `ai` | Language models and search by meaning | `scafra-ai` |
| `vault` | Settings from HashiCorp Vault and OpenBao | `scafra-config-vault` |
| `aws` | Settings from AWS Secrets Manager and Parameter Store | `scafra-config-aws` |
| `azure` | Settings from Azure Key Vault | `scafra-config-azure` |
| `google` | Settings from Google Secret Manager | `scafra-config-google` |
| `test` | Tests with `#[scafra::test]` | `scafra` |
| `github-actions` | Checks of each push on GitHub | `scafra` |
| `gitlab-ci` | Checks of each push on GitLab | `scafra` |
