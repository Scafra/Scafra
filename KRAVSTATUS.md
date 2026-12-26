# Kravstatus for Scafra 2.0.0-rc.4

Kravspecifikationen er delt i fem faser, og alt, der skal bygges, er med i denne
udgave. De elleve krav, som specifikationen udskyder til 2.x, er også bygget. To af dem,
HTTP/3 og hot patching, er eksperimenter, som specifikationen beder om.
Udgaven hedder rc (release candidate) og ikke 2.0.0, fordi nogle krav kræver
andre end os selv. De står i afsnittet [Det kræver andre](#det-kræver-andre).

| Fase | ✅ Bygget og testet | 🟡 Delvist | ❌ Mangler |
| --- | ---: | ---: | ---: |
| 1 (57 krav) | 56 | 1 | 0 |
| 2 (48 krav) | 46 | 2 | 0 |
| 3 (43 krav) | 42 | 1 | 0 |
| 4 (41 krav) | 41 | 0 | 0 |
| 5 (10 krav) | 9 | 1 | 0 |
| 2.x, "Kan" (11 krav) | 11 | 0 | 0 |

✅ betyder, at acceptkriteriet er afprøvet med en test eller en kørsel. 🟡
betyder, at funktionen virker, men at hele acceptkriteriet ikke er afprøvet.

## Det, der mangler eller afviger

| Krav | Status | Hvad mangler |
| --- | --- | --- |
| CLI-01 Installeres med én kommando på Linux, macOS og Windows | 🟡 | Scripts til installation er skrevet og prøvet med en færdig fil. Filerne findes først, når projektet udgives på GitHub. |
| CF-09 JSON Schema genereres for al konfiguration | 🟡 | Virker i det program, som VS Code bruger til YAML. Ikke prøvet i RustRover. |
| TST-10 Virker med `cargo test` og `cargo nextest` | 🟡 | Begge er kørt her, men ikke i GitHub. |
| OPS-04 Skabeloner til GitHub Actions og GitLab CI | 🟡 | Skabelonerne er godkendt af `actionlint` og af GitLabs eget skema, og det, de kører, består her. De er ikke kørt hos GitHub eller GitLab. |
| OPS-03 Softwareliste (SBOM) og proveniens | 🟡 | Beviset for proveniens laves først ved en rigtig udgivelse på GitHub. |

## Alle krav i fase 1

| Krav | Status | Hvordan det er afprøvet |
| --- | --- | --- |
| DI-01 Services oprettes gennem konstruktør-injektion uden `Default` | ✅ | `examples/orders` og tests i `scafra-build` |
| DI-02 Et felt kan være `Arc<dyn Trait>`, når præcis én udbyder findes | ✅ | `showcase`: en implementering udskiftes, uden at forbrugeren ændres |
| DI-04 Udbydere kan returnere tredjepartstyper direkte | ✅ | `showcase` og testprojektet `foreign_output` bruger typer fra andre pakker. Afprøvet med `HashMap`, `String` og `Duration`, ikke med `reqwest::Client` |
| DI-05 Typer genkendes på fuld sti og ikke kun på navn | ✅ | Testprojekterne `same_name`, `ambiguous` og `qualified` |
| DI-06 Flere udbydere af samme type adskilles med en typet kvalifikator | ✅ | `showcase` og tests i `scafra-build`. Kvalifikatoren er en Rust-type, så en slåfejl kan ikke kompilere |
| DI-08 Komponenter kan komme fra andre crates | ✅ | `tests/worker` bruger pakken `greeting-kit` uden at nævne den |
| DI-09 Standardudbydere viger for applikationens egne | ✅ | Tests i `scafra-build` og `showcase`: standardudbyderen viger. Selve `PgPool` følger samme regel |
| DI-14 Manglende udbyder, cyklus og tvetydighed stopper buildet | ✅ | Testprojekterne `missing`, `cycle` og `duplicate` stopper buildet med fil og linje |
| DI-16 Grafen kan bygges uden HTTP | ✅ | `tests/worker` bruger samme komponenter uden webserver |
| DI-18 Fejl under opstart ruller allerede startede ressourcer tilbage | ✅ | Testene for tilbagerulning fra 0.1 består |
| LC-01 Hooks ved opstart, klar og nedlukning, både synkrone og asynkrone | ✅ | `showcase` tester rækkefølgen. Den står i `docs/guide.md` |
| LC-02 Readiness slår fra, før serveren holder op med at tage imod | ✅ | `tests/lifecycle`: 8 klienter under et skift mellem to processer, ingen tabte kald |
| LC-03 Hele nedlukningen har én samlet tidsfrist | ✅ | `tests/lifecycle`: både en asynkron og en synkron hook, der hænger, stoppes til tiden |
| CF-01 Rækkefølgen fra 0.1 bevares: standard, fil, profil, miljø, eksplicit | ✅ | Testmatricen fra 0.1 består. Tre af dens forventninger er opdateret, se nedenfor |
| CF-05 Typet konfiguration injiceres i komponenter | ✅ | `examples/orders`. Typen hedder `Settings<T>` og ikke `Config<T>`, fordi `Config` er navnet på makroen |
| CF-06 Alle fejl i konfigurationen vises på én gang | ✅ | `tests/lifecycle`: tre fejl giver tre linjer med nøgle, kilde og type |
| CF-07 Fejlen nævner altid den nøgle, der mangler | ✅ | `tests/lifecycle`: JWT uden udsteder nævner `security.jwt.issuer_uri` |
| CF-08 Hemmeligheder har typen `Secret<T>` | ✅ | Tests af `Secret` og af skjulte værdier i `scafra-config` |
| WEB-01 Alle gængse HTTP-metoder: GET, POST, PUT, PATCH, DELETE, HEAD, OPTIONS | ✅ | `showcase`: alle syv metoder |
| WEB-02 Alle extractors fra Axum virker i en controller | ✅ | `showcase`, `tests/shop` (upload) og `tests/portal` (WebSocket og `ConnectInfo`) |
| WEB-03 Dobbelte og modstridende routes stopper buildet eller opstarten | ✅ | Test i `scafra-build` ved build og `duplicate_routes` ved opstart |
| WEB-04 Validering med `Valid<T>` for body, query og path | ✅ | `showcase`: alle felter med fejl kommer med |
| WEB-05 Fejl returneres som `application/problem+json` efter RFC 9457 | ✅ | `examples/orders` og `http_errors` |
| WEB-06 Interne fejl afslører ikke detaljer | ✅ | `showcase` og `http_errors`. Detaljen skrives på niveauet `debug` |
| WEB-09 Tower-middleware kan sættes på app, controller og route | ✅ | `showcase`: lag på app, controller og route, blandt andet fra `tower-http` |
| WEB-10 CORS, komprimering, request-id, tidsgrænser og størrelsesgrænser | ✅ | `showcase` og `operational_config` |
| WEB-19 En rå Axum-router kan flettes ind | ✅ | `showcase`: en indsat Axum-route svarer 401 uden login |
| OA-01 OpenAPI 3.1 genereres ud fra controllers og typer | ✅ | Dokumentet fra `examples/orders` er godkendt af `openapi-spec-validator` 0.9.0 |
| OA-02 Dokumentationskommentarer bliver til beskrivelser | ✅ | `showcase` og test i `scafra-openapi` |
| OA-04 En interaktiv API-side findes i dev-tilstand | ✅ | Kørt med en release-udgave af `examples/orders`: `/docs` og `/openapi.json` svarer 404, og 200 når `openapi.enabled` er sat til |
| DB-01 PostgreSQL gennem SQLx | ✅ | Databasetests mod PostgreSQL 16. Version 14, 15, 17 og 18 står i et workflow, der ikke er kørt |
| DB-02 Forbindelsespuljen oprettes, overvåges og lukkes af rammeværket | ✅ | Databasetest af pulje, health og metrics |
| DB-03 `#[repository]` på et trait genererer CRUD | ✅ | Databasetest af opret, hent, opdater, slet og sider |
| DB-05 `#[transactional]` med commit ved `Ok` og rollback ved `Err`, panik eller annullering | ✅ | Databasetests af `Ok`, `Err`, panik og annullering |
| DB-06 Transaktionen kan også styres eksplicit med `Tx` | ✅ | Databasetest. Begge former står side om side i `docs/guide.md` |
| DB-08 Kald til en transaktionel metode inden for samme type virker | ✅ | Databasetest af kald inden for samme type |
| DB-09 Migreringer køres med CLI eller ved opstart | ✅ | Databasetest med 4 samtidige kørsler. `orders migrate` er kørt i hånden |
| SEC-01 Routes er lukkede, når sikkerhed er slået til | ✅ | `showcase`: en route uden politik svarer 401 |
| SEC-02 JWT-validering med JWKS, rotation, udsteder og modtager | ✅ | Alle sikkerhedstests fra 0.1 består, inklusive JWKS og rotation |
| SEC-06 Roller og scopes på controller og route | ✅ | Sikkerhedstests og `examples/orders` |
| SEC-10 Sikre headers og streng CORS som standard | ✅ | `showcase` tester headers og CORS med standardindstillinger |
| OBS-04 Prometheus-endpoint med rigtige målinger | ✅ | `showcase`: antal, varighed og fejl pr. route |
| OBS-06 JSON-logs i produktion og læsbare logs i dev | ✅ | `tests/lifecycle`: begge formater har sporings-id |
| ACT-01 `health` med liveness, readiness og startup | ✅ | Kørt i hånden: PostgreSQL blev stoppet, `/ready` svarede 503 og `/live` 200, og begge svarede 200 igen bagefter. `/health/started` er opstartstjekket |
| ACT-05 Kun `health` er åben som standard | ✅ | Målinger og rapporter kræver en rolle eller en nøgle, og der advares, når `metrics` er åben uden sikkerhed |
| DEV-01 `scafra dev` bygger og genstarter ved ændringer | ✅ | `scripts/check-dev-restart.py`: over 1.000 kald, mens koden blev ændret tre gange, og ingen blev afvist. Porten holdes åben mellem to versioner. På Windows åbner hver version den igen |
| TST-01 `#[scafra::test]` starter hele applikationen eller en del af den | ✅ | `#[scafra::test]` bruges i `orders`, `showcase` og startprojektet |
| TST-02 Enhver udbyder kan udskiftes typesikkert | ✅ | Testprojektet `wrong_replacement` kan ikke kompilere |
| TST-06 Brugere, roller og scopes kan efterlignes | ✅ | `examples/orders`: `as_user` og `with_roles` |
| CLI-01 Installeres med én kommando på Linux, macOS og Windows | 🟡 | `scripts/check-install.sh` og `install.ps1` i PowerShell: filen installeres, og en ændret fil afvises. **Der er ingen udgivelse at hente fra endnu** |
| CLI-02 `scafra new` er interaktiv og kan også styres med flag | ✅ | Alle fem slags projekter er genereret, bygget og startet uden rettelser |
| CLI-06 `scafra expand` viser genereret kode | ✅ | Kørt i hånden på startprojektet med PostgreSQL |
| EXT-03 Starters samler afprøvede versioner | ✅ | `examples/orders` bruger kun `starter-api` |
| DX-01 En route kan være en almindelig funktion uden controller | ✅ | `examples/minimal` startes af en test |
| DX-02 Funktioner og controllers kan blandes og bruger samme DI | ✅ | `examples/orders` blander funktioner og en controller |
| DX-03 Den mindste applikation er højst 10 linjer Rust | ✅ | `examples/minimal`: 9 linjer, og testen fejler over 10 |
| DX-04 Almindelige opgaver kræver ingen livstider, `Pin` eller egne makroer | ✅ | Skabelonen med PostgreSQL er gennemsøgt: ingen livstider, `Pin` eller egne makroer |

## Alle krav i fase 2

| Krav | Status | Hvordan det er afprøvet |
| --- | --- | --- |
| DI-03 Generiske services og udbydere understøttes med konkrete typer | ✅ | `tests/graph`: to konkrete udgaver af samme generiske type i én graf |
| DI-07 Alle udbydere af et trait kan injiceres som en ordnet liste | ✅ | `tests/graph`: listen følger `order` |
| DI-10 Komponenter kan vælges ud fra Cargo-feature eller byggeprofil | ✅ | `tests/graph`: komponenter bag en Cargo-feature er ikke med |
| DI-11 Komponenter kan slås til og fra med konfiguration ved opstart | ✅ | `tests/graph`, `scafra explain conditions` og en linje i loggen ved opstart |
| DI-12 Scopes: singleton, pr. request og ny ved hver injektion | ✅ | `tests/graph` og et testprojekt, der ikke kan bygges |
| DI-13 Dyre komponenter kan oprettes ved første brug | ✅ | `tests/graph`: samtidige kald opretter én |
| DI-15 Komponenter, ingen bruger, fjernes og nævnes i en rapport | ✅ | `tests/graph` og `scafra explain graph` |
| DI-17 Uafhængige asynkrone ressourcer kan startes parallelt | ✅ | Test med to langsomme ressourcer |
| LC-04 Baggrundsopgaver startes gennem en overvåget opgavestyring | ✅ | Test af panik, log og genstart |
| LC-05 Applikationstyper: `web`, `worker`, `cli` og kombinationer | ✅ | `scafra new --kind web/worker/cli`: alle er bygget og testet |
| CF-02 TOML understøttes sammen med YAML og properties | ✅ | Samme test kører mod alle tre formater |
| CF-03 Kommandolinjeargumenter kan overskrive en nøgle | ✅ | Test af rækkefølgen |
| CF-04 Flere profiler kan være aktive samtidig | ✅ | Test med to profiler |
| CF-09 JSON Schema genereres for al konfiguration | 🟡 | `scripts/check-editor.sh`: sproget til YAML i VS Code finder forkerte typer og navne og foreslår felter. **Ikke prøvet i RustRover** |
| CF-12 Ukendte nøgler afvises med forslag | ✅ | Test med stavefejl |
| WEB-07 API-versionering på sti, header, query eller medietype | ✅ | `showcase`: alle fire strategier og `Deprecation` |
| WEB-08 Standardtyper til sider, sortering og filtrering | ✅ | `tests/shop` og `examples/orders` |
| WEB-12 Upload og download som stream | ✅ | Målt: 1 GB op og ned hævede hukommelsen med cirka 1 MB |
| OA-03 Valideringsregler, fejlsvar og sikkerhed er med | ✅ | Test af længder, fejlsvar og sikkerhed i dokumentet |
| OA-05 `scafra openapi export` skriver filen uden at starte serveren | ✅ | Kørt uden database |
| DB-04 Egne forespørgsler skrives i SQL og kontrolleres ved kompilering | ✅ | `tests/shop/broken` kan ikke bygges, og fejlen peger på forespørgslen |
| DB-07 Isolation, kun læsning, tidsgrænse og indlejring med savepoints | ✅ | Databasetests af hver indstilling |
| DB-10 I produktion køres migreringer ikke automatisk som standard | ✅ | `tests/shop/tests/release.rs`: release-binæren stopper med SCF0604 |
| DB-11 Flere databaser i samme applikation | ✅ | `tests/shop`: to puljer |
| DB-13 Optimistisk låsning og felter for oprettet og ændret | ✅ | Databasetest: 409 ved forældet version |
| DB-19 Relationer mellem entities hentes eksplicit og samlet | ✅ | Test tæller forespørgsler |
| DB-20 Typede fabrikker til testdata og startdata | ✅ | `tests/shop` og `scafra db seed` |
| DB-21 SQLite og MySQL med samme repository-API | ✅ | 51 databasetests mod PostgreSQL 16, MySQL 8.4 og SQLite |
| MSG-01 Typede events inden for applikationen | ✅ | Tests af `#[on_event]` |
| MSG-02 En lytter kan køre før commit, efter commit eller asynkront | ✅ | Databasetests af commit og rollback |
| ACT-02 Hver udvidelse leverer sit eget health check | ✅ | Databasen og `scafra-redis` leverer selv deres kontrol |
| ACT-03 `info` viser applikationens version, commit og byggetid | ✅ | `tests/shop/tests/release.rs`: navn, version, commit og byggetid |
| DEV-02 Byggefejl vises i terminal og browser | ✅ | Kørt i hånden: siden viser fejlen og kommer sig igen |
| DEV-03 Dev Services starter manglende tjenester i containere | ✅ | PostgreSQL, MySQL og Redis startes uden URL |
| DEV-05 Docker og Podman understøttes | ✅ | Kørt med Docker og med Podman: database i dev og test, `scafra services` og `scafra package` |
| DEV-06 Dev Services findes ikke i en release-binær | ✅ | `tests/shop/tests/release.rs` gennemsøger binæren |
| TST-03 Kald sker i hukommelsen eller over en rigtig port | ✅ | Samme test kører i hukommelsen og over en rigtig port |
| TST-04 Hver databasetest er isoleret | ✅ | `examples/orders`: 103 tests med 100 tråde mod samme server |
| TST-05 Testcontainere genbruger motoren fra Dev Services | ✅ | Begge bruger den samme beskrivelse af containeren |
| TST-10 Virker med `cargo test` og `cargo nextest` | 🟡 | Kørt med begge her. **Workflowet er skrevet, men ikke kørt hos GitHub** |
| CLI-03 `scafra add postgres` tilføjer en udvidelse | ✅ | Tests og kørsler på genererede projekter |
| CLI-04 `scafra generate` laver resource, service, repository, job, migration og test | ✅ | Genereret kode består tests, `clippy -D warnings` og `cargo fmt --check` |
| CLI-05 `scafra explain` forklarer graf, betingelser, konfiguration og sikkerhed | ✅ | Tests og kørsler i hånden |
| CLI-07 `scafra doctor` kontrollerer værktøjer og opsætning | ✅ | Kørt i hånden |
| CLI-08 `scafra db` styrer migreringer, nulstilling og testdata | ✅ | Kørt i hånden. Nulstilling afvises mod en produktionsprofil |
| EXT-01 Offentlig API til tredjepartsudvidelser | ✅ | `scafra-redis` ligger i sin egen pakke og bruger kun den offentlige API |
| MOD-01 Applikationen kan opdeles i moduler med tydelig offentlig flade | ✅ | `tests/shop/broken` og 4 tests i `scafra-build` |
| DX-05 Hver fejl fra Scafra har en kode og en forklaring | ✅ | En test kræver, at hver kode har en forklaring, og at hver forklaring bruges |

## Alle krav i fase 3

| Krav | Status | Hvordan det er afprøvet |
| --- | --- | --- |
| LC-06 Opstartstrin måles | ✅ | Kørt på startprojektet: viser tid for hver komponent. Også på `/actuator/startup` |
| WEB-11 Server-Sent Events og WebSocket med samme DI og sikkerhed | ✅ | `tests/portal`: WebSocket med login, afvisning af fremmede sider og nedlukning med åbne forbindelser |
| WEB-13 HTTP/2 og TLS med genindlæsning af certifikat | ✅ | Test med nyt certifikat uden genstart, og `tests/operations/measured.rs` med HTTP/2 over HTTPS |
| WEB-15 Rate limiting pr. IP, bruger eller egen nøgle | ✅ | `tests/portal` lokalt og `tests/extensions` med to instanser mod Valkey |
| WEB-18 Statiske filer leveres med komprimering og cache-headers | ✅ | `tests/portal` og startprojektet |
| OA-06 Brud på kontrakten opdages i CI | ✅ | Tests i `scafra-cli` og kørt på et projekt, hvor et felt blev fjernet |
| DB-16 Langsomme forespørgsler og N+1-mønstre vises i dev-tilstand | ✅ | `tests/operations/devui.rs` |
| DB-17 Redis som udvidelse. Bruges også til sessioner og cache | ✅ | `tests/extensions` mod Valkey: pulje, health, container, sessioner og grænser. Cache i `tests/partners` |
| SEC-03 Login med OpenID Connect og PKCE | ✅ | `tests/keycloak`: login og logout mod en rigtig Keycloak |
| SEC-04 Sessioner i database eller Redis | ✅ | `tests/portal`: cookie og nyt id ved login. Database i startprojektet og Valkey i `tests/extensions` |
| SEC-05 Lokale brugere med Argon2id | ✅ | Tests af hævede parametre og ny hash ved login |
| SEC-07 Politikker skrives som typede Rust-funktioner | ✅ | `tests/portal/src/documents.rs` |
| SEC-08 Politikker gælder også services, job og beskeder | ✅ | `tests/portal`: et kald til en service afvises. Beskeder i `tests/messages` |
| SEC-09 CSRF-beskyttelse, når der bruges cookies | ✅ | `tests/portal`: en anden side kan ikke bruge cookien |
| SEC-14 Revisionslog for login, afvisning og ændring af rettigheder | ✅ | Tests mod log og database. Login og afvisning logges selv. Ændring af rettigheder logger applikationen med `Audit` |
| SEC-15 `scafra explain security` viser politikken for alle routes | ✅ | `scafra explain security --fail-on-open` |
| JOB-01 `#[scheduled]` med cron, fast takt og fast forsinkelse | ✅ | Tests af begge skift mellem sommer- og vintertid |
| JOB-02 Asynkrone job med DI og fejltyper | ✅ | `tests/shop/src/upkeep.rs` |
| JOB-03 Kun én instans kører jobbet, når det ønskes | ✅ | Databasetest med tre instanser på PostgreSQL, MySQL og SQLite |
| JOB-04 Politik for overlap og missede kørsler | ✅ | En test pr. politik med styret ur |
| OBS-01 Logs, metrics og traces sendes med OpenTelemetry (OTLP) | ✅ | `tests/operations/telemetry.rs`: en modtager får alle tre over OTLP. Ikke prøvet mod en færdig collector |
| OBS-02 OpenTelemetrys semantiske konventioner følges | ✅ | Navnene kontrolleres i `tests/operations/telemetry.rs` |
| OBS-03 Automatisk sporing af HTTP, SQL, klienter, beskeder og job | ✅ | Tests af HTTP, SQL, job, klienter, beskeder og gRPC |
| OBS-05 Egne målinger med `#[timed]`, `#[counted]` og injiceret `Meter` | ✅ | `tests/operations/measured.rs`. Tekst som etiket kan ikke kompilere |
| OBS-07 Logniveau kan ændres i drift | ✅ | `tests/operations/reports.rs` |
| ACT-04 Endpoints til komponenter, betingelser, konfiguration, routes, logniveauer og migreringer. Job og cache leverer deres egne | ✅ | `tests/operations/reports.rs`. Cache i `tests/partners` |
| ACT-06 Actuator kan køre på egen port | ✅ | `tests/operations/reports.rs` |
| DEV-07 Løbende test af det, der er ændret | ✅ | `scafra test --watch`, kørt i hånden og tests af udvælgelsen |
| DEV-08 Dev UI med routes, graf, konfiguration, SQL, job og mail | ✅ | `tests/operations/devui.rs` og gennemgået i Chrome |
| DEV-09 Dev UI svarer kun lokalt | ✅ | `tests/operations/devui.rs` |
| TST-07 Uret kan styres | ✅ | `app.advance(...)` i `tests/shop` |
| TST-09 Kontrakttest mod OpenAPI | ✅ | `tests/shop`: `with_contract()` og et svar, der ikke passer |
| CLI-10 Output som JSON | ✅ | `explain`, `expand`, `db status`, `services`, `doctor`, `openapi diff`. `openapi export` og `config schema` skriver altid JSON |
| EXT-02 En udvidelse kan levere udbydere, konfiguration, health, Dev Service, testudgave og Dev UI-side | ✅ | Skabelonen er genereret, bygget og kørt med en rigtig container |
| EXT-04 Udvidelser angiver, hvilke Scafra-versioner de passer til | ✅ | Tests i `scafra-build` og kørt med en forkert version: SCF0112 |
| MOD-02 Modulernes afhængigheder kan vises og testes | ✅ | Tests i `scafra-build`, `scafra explain modules` og `app.assert_no_module_cycle()` |
| INT-03 Mail med skabeloner | ✅ | Tests mod en SMTP-server i processen. Vist i Dev UI |
| OPS-01 `scafra package` laver et lille container-image | ✅ | 65 MB. Kørt som bruger 65532, med skrivebeskyttet filsystem og uden shell |
| OPS-04 Skabeloner til GitHub Actions og GitLab CI | 🟡 | Alle ni startprojekter består det, som skabelonen kører, og skabelonerne er godkendt af `actionlint` og GitLabs skema. **De er ikke kørt hos GitHub eller GitLab** |
| FS-01 Startpakke med oprettelse, login, glemt kodeord, bekræftet mail og tofaktor | ✅ | 15 tests i det nye projekt, og gennemgået i Chrome |
| FS-02 Server-renderet HTML med typede skabeloner og HTMX | ✅ | `tests/portal` og startprojektet |
| FS-03 Formularer med validering, gamle værdier og CSRF | ✅ | Startprojektets tests og gennemgået i Chrome |
| MIG-05 Gamle kodeord kan bruges ved første login | ✅ | Tests af bcrypt og PBKDF2 |

## Alle krav i fase 4

| Krav | Status | Hvordan det er afprøvet |
| --- | --- | --- |
| CF-10 Import fra filer, Kubernetes-mapper, Vault og cloud-tjenester | ✅ | `scripts/check-config-sources.sh` mod en rigtig Vault og mod programmer, der efterligner AWS, Azure Key Vault og Google Secret Manager. Login med en hemmelighed hos Azure er ikke prøvet mod en rigtig konto |
| WEB-16 Idempotency-nøgler på POST | ✅ | `tests/extensions/repeated.rs`, også med svar delt i Redis |
| WEB-17 ETag og betingede requests | ✅ | `tests/extensions/repeated.rs`: 304 og 412 |
| OA-07 Klienter kan genereres til TypeScript og Rust | ✅ | `scripts/check-openapi.sh`: begge klienter kompilerer og når en kørende applikation |
| DB-12 Læsereplikaer | ✅ | Databasetest med to databaser |
| DB-14 SeaORM kan bruges i stedet for SQLx-repositories | ✅ | `tests/toolbox`: begge i én transaktion, også ved rollback |
| DB-15 Lejeradskillelse på række, skema eller database | ✅ | `crates/scafra/tests/tenants.rs` på PostgreSQL, MySQL og SQLite og alle tre måder |
| SEC-11 Udgående kald kan begrænses til tilladte adresser | ✅ | Tests af interne adresser, også efter omdirigering og DNS-opslag |
| SEC-12 API-nøgler med hash, udløb og scopes | ✅ | `tests/toolbox/keys.rs` |
| SEC-13 Passkeys (WebAuthn) | ✅ | `tests/toolbox/keys.rs` med en softwarenøgle. Ikke prøvet med en fysisk nøgle |
| CL-01 Deklarativ klient på et trait med `#[http_client]` | ✅ | `tests/partners` |
| CL-02 Adresse, tidsgrænser, TLS og login styres pr. klient i konfigurationen | ✅ | `crates/scafra-client/tests/network.rs`: tidsgrænsen er der altid, og login med OAuth. Egen certifikatudsteder og klientcertifikat er bygget, men ikke testet |
| CL-03 Retry med eksponentiel ventetid og jitter | ✅ | `tests/partners` |
| CL-04 Circuit breaker, samtidighedsgrænse og fallback | ✅ | `tests/partners` og `tests/operations` |
| CL-05 Robusthed kan bruges på alle asynkrone metoder | ✅ | Tests af `#[retry]` på en service uden HTTP |
| CL-06 Sporing og bruger-token kan føres videre | ✅ | `tests/partners` |
| CL-07 Klienter kan udskiftes i test uden netværk | ✅ | `FakeHttp` i `tests/partners` |
| CA-01 `#[cached]`, `#[cache_put]` og `#[cache_evict]` | ✅ | `tests/partners` |
| CA-02 Lokal cache med Moka og delt cache med Redis | ✅ | Samme test lokalt og mod Redis |
| CA-03 Samtidige opslag på samme nøgle beregnes én gang | ✅ | 100 samtidige kald giver én beregning |
| CA-04 Levetid, størrelse, hitrate og tømning pr. cache | ✅ | Tests af målinger og Dev UI |
| CA-05 Fejl i Redis vælter ikke applikationen som standard | ✅ | `tests/partners`: Redis svarer ikke, og fejlene tælles |
| MSG-03 Transaktionel outbox i databasen | ✅ | Processen slås ihjel igen og igen, mens den tager ordrer: cirka 290 ordrer, ingen tabt og ingen dobbelt |
| MSG-04 Ens model for Kafka, NATS JetStream og AMQP. Kafka er krævet, de to andre følger | ✅ | `tests/messages` kører uændret mod Kafka, NATS og RabbitMQ |
| MSG-05 Kvittering, retry, dead letter og samtidighed pr. forbruger | ✅ | `tests/messages` |
| MSG-06 Hjælp til idempotente forbrugere | ✅ | `tests/messages`: `once` |
| MSG-07 Beskeder tømmes pænt ved nedlukning | ✅ | `tests/messages` og nedbrudstesten |
| JOB-05 Varig jobkø i PostgreSQL uden ekstra infrastruktur | ✅ | Databasetests med flere instanser på tre databaser |
| JOB-06 Prioritet, udsættelse, retry og annullering | ✅ | Databasetests og knapper i Dev UI |
| DEV-04 Hver udvidelse, der bruger en ekstern tjeneste, har en Dev Service | ✅ | PostgreSQL, MySQL, Redis, Kafka, NATS, RabbitMQ og Keycloak startes. Mail vises uden server |
| TST-08 Events, mails, beskeder og job kan efterses | ✅ | `KeptEvents`, `Outbox`, `KeptMessages` og `run_job` |
| INT-01 gRPC-server og -klient med tonic | ✅ | `tests/toolbox` |
| INT-04 Fillager med fælles API til disk, S3, Azure og Google Cloud | ✅ | `scripts/check-storage.sh`: samme test mod disk, RustFS (som S3), Azurite (Azure) og fake-gcs-server (Google Cloud). Ikke prøvet mod en rigtig konto |
| OPS-02 Kubernetes-manifester kan genereres | ✅ | `scripts/check-kubernetes.sh`: fire slags projekter følger skemaerne. Ikke kørt i en rigtig klynge |
| FS-04 CRUD-sider kan genereres ud fra en model | ✅ | Genereret i to slags projekter, hvor de genererede tests består |
| FS-05 Notifikationer med mail, database og webhook som kanaler | ✅ | `tests/toolbox`: mail, indbakke, webhook og live |
| FS-06 Realtid med kanaler og adgangskontrol oven på WebSocket og SSE | ✅ | `tests/toolbox/news.rs`, og `tests/extensions` med to instanser gennem Redis |
| FS-07 Skabelon med API og separat React- eller Vue-frontend | ✅ | `scripts/check-frontend.sh`, og begge er prøvet i Chrome mod en kørende applikation |
| MIG-02 En eksisterende database kan bruges uden ændringer | ✅ | `scripts/check-import.sh` mod tre databaser |
| MIG-03 Scafra kan sættes foran et gammelt system og overtage én route ad gangen | ✅ | `tests/extensions/old.rs`. WebSocket sendes ikke videre |
| MIG-04 OpenAPI fra det gamle system kan blive til kode | ✅ | `scripts/check-openapi.sh` |

## Alle krav i fase 5

| Krav | Status | Hvordan det er afprøvet |
| --- | --- | --- |
| OA-08 OpenAPI 3.2 kan vælges | ✅ | `tests/shop/src/feed.rs`: Server-Sent Events står i dokumentet |
| MSG-08 AsyncAPI-dokument for alle emner | ✅ | `scafra asyncapi` og en test i `tests/messages` |
| CLI-09 `scafra upgrade` flytter et projekt til en ny version | ✅ | Tests i `upgrade.rs`, og `examples/async-resource` er flyttet med den |
| EXT-05 Katalog over udvidelser | ✅ | `scafra catalog` og `docs/catalogue.md`, som en test sammenligner |
| INT-02 GraphQL med async-graphql | ✅ | `tests/toolbox/src/tickets.rs`: services, roller og grænser |
| INT-05 MCP-server til AI-agenter | ✅ | `tests/toolbox/src/agents.rs`: kun `#[tool]` er synlig, og politikker gælder |
| INT-07 Oversættelse af fejl og skabeloner | ✅ | `tests/toolbox/src/orders.rs`: sproget vælges ud fra `Accept-Language` eller en cookie |
| OPS-03 Softwareliste (SBOM) og proveniens | 🟡 | `scripts/sbom.py` følger skemaet for CycloneDX 1.6. Beviset for proveniens laves først ved en rigtig udgivelse på GitHub |
| MIG-01 Guider fra Spring, ASP.NET Core, Laravel og Symfony | ✅ | `docs/guides`: samme applikation i fem frameworks, og alle fem består de samme tre tests |
| MIG-06 Vejledning fra Scafra 0.1 til 2.0 | ✅ | `docs/upgrading.md`, og de gamle tests består før og efter |

## Krav, der var udskudt til 2.x

Specifikationen siger **Kan** om disse, så de er ikke en betingelse for 2.0.0.

| Krav | Status | Hvordan det er afprøvet |
| --- | --- | --- |
| FS-08 Administrationssider til data og job | ✅ | `tests/office`: adgang kræver en rolle, hver ændring er i revisionsloggen, og siderne er set i Chrome |
| INT-06 Feature flags efter OpenFeature | ✅ | `tests/office/src/checkout.rs`: skiftes i test, i drift og mellem to instanser. Ord og begrundelser følger OpenFeature. **Ikke prøvet med flagd, Unleash eller LaunchDarkly** |
| JOB-07 Batch i bidder med genstart fra sidste punkt | ✅ | `tests/office/tests/crash.rs`: en import på 1.000.000 rækker bliver slået ihjel to gange. Den tredje kørsel gør den færdig, og hver række er der én gang |
| DB-18 Vektorsøgning med pgvector | ✅ | `tests/search` mod PostgreSQL 16 med pgvector 0.6. Kolonnen, søgningen og målte tider står i `docs/guide.md` |
| FS-09 Fælles API til sprogmodeller, embeddings og agenter | ✅ | `tests/office/src/questions.rs`: Claude og OpenAI skiftes i konfigurationen. **Prøvet mod servere, der efterligner dem, og ikke med en rigtig nøgle** |
| CF-11 Konfiguration, der genindlæses i drift | ✅ | `tests/operations/tests/reload.rs` som rigtig proces: en ny værdi bruges uden genstart, og en forkert værdi afvises samlet |
| WEB-14 HTTP/3 | ✅ | **Eksperiment.** Test i `scafra-web` med en rigtig HTTP/3-klient: store kald, afbrudte svar, forkerte længder og pæn nedlukning. **Ikke prøvet i en browser** |
| SEC-16 mTLS mellem services | ✅ | `tests/operations/tests/certificates.rs`: to services kender hinanden på certifikatet, et ukendt navn er ikke et login, og et nyt certifikat bruges uden genstart |
| CA-06 To niveauer af cache | ✅ | `tests/partners` mod Valkey: en ændring i én instans fjerner værdien i den anden |
| MSG-09 CloudEvents | ✅ | `tests/messages/tests/crash.rs` mod Kafka, NATS og RabbitMQ: to services med hvert sit format bliver slået ihjel igen og igen, og ingen besked mangler eller kommer to gange |
| DEV-10 Hot patching | ✅ | **Eksperiment** med Subsecond. Kørt i hånden på Linux: ny kode i routes og services er i den samme proces efter 0,7 til 0,8 sekunder. Nye routes og felter kræver stadig en genstart |

## Bygget ud over specifikationen

| Del | Hvordan det er afprøvet |
| --- | --- |
| Login med LDAP og Active Directory | `tests/company` mod OpenLDAP, og `scripts/check-active-directory.sh` mod Samba som domænecontroller. **Ikke prøvet mod en Active Directory fra Microsoft** |
| Login med SAML 2.0 | `tests/company` mod Keycloak. Krypterede svar, signerede forespørgsler, login, der begynder hos udbyderen, og fælles logout er ikke med. **Ikke prøvet mod Entra ID, AD FS eller Okta** |
| Jobs i kæder | `crates/scafra/tests/databases.rs` mod PostgreSQL, MySQL og SQLite |

## Krav til kvalitet

### Ydelse

Tallene står i [docs/performance.md](docs/performance.md), også dem, hvor Scafra
ikke er bedst. De er fra en virtuel maskine med fire kerner.

| Krav | Status | Hvordan det er afprøvet |
| --- | --- | --- |
| P-01 Mindst 95 % af håndskrevet Axum | 🟡 | Database, HTML og blandet: 122 til 171 %. **JSON: 88 %. Login: 82 %** (66 % i rc.3). Forskellen er de cirka 3 µs, som log, målinger og grænser koster ved hvert kald. Login er målt med samme token hver gang, og det er det bedste tilfælde: et nyt token koster 20 µs mod 15 µs for et, der er set før. Mod Axum med de samme beskyttelser er Scafra hurtigere i alle seks opgaver |
| P-02 Første svar på under 20 ms med `starter-api` | ✅ | 12 ms, `scripts/check-footprint.py` |
| P-03 Under 15 MB hukommelse i hvile | ✅ | 12 MB |
| P-04 Release-program under 15 MB | ✅ | 13,0 MB |
| P-05 Første debug-bygning under 60 s | 🟡 | **42 til 61 s** på fire kerner. Forskellen er, hvor hurtig den virtuelle maskine var den dag, for rc.3 svinger på samme måde. Den sidste tid går med at vente på `sqlparser`, som kontrollerer SQL under bygningen |
| P-06 Ny bygning efter en ændring på under 2 s, og under 5 s med 200 komponenter | ✅ | 1,0 til 1,4 s, og 2,5 s i et genereret projekt med 200 komponenter og 20 routes |
| P-07 Loft over afhængigheder | ✅ | `scripts/check-dependencies.sh`: 238 pakker med `starter-api`, 138 med `web` |
| P-08 Ingen opslag og ingen ekstra hukommelse til komponenter i en request | 🟡 | Ingen opslag, og `tests/memory` viser, at tre komponenter koster lige så få allokeringer som én. Men en route med komponenter har syv små allokeringer mere end en route helt uden, fordi Axum kopierer routens funktion for hvert kald |
| P-09 Hurtigst i sin egen sammenligning | 🟡 | Højeste median af alle rammeværker i fem af seks opgaver, også mod Spring Boot, Quarkus, Micronaut, ASP.NET Core, Laravel og Symfony. **Læsning er uafgjort med Quarkus**, hvis median er 0,3 % højere, og blandet er tæt |

### Sikkerhed

| Krav | Status | Hvordan det er afprøvet |
| --- | --- | --- |
| S-01 Ingen `unsafe` | ✅ | `#![forbid(unsafe_code)]` i alle biblioteker. CLI’en har ét kald til Windows |
| S-02 Ingen egen kryptografi | ✅ | Bibliotekerne står i `docs/threat-model.md` |
| S-03 Sikkerhedskontrol ved opstart i produktion | ✅ | `tests/lifecycle` og tests i `scafra-web` |
| S-04 Kendte sårbarheder og licenser kontrolleres | ✅ | `cargo deny` og `cargo audit` består her. To sårbarheder ligger i kode, som Scafra ikke kører, og grunden står i `deny.toml` |
| S-05 Signerede udgivelser fra CI uden langlivede nøgler | 🟡 | Skrevet i `publish.yml`, men aldrig kørt |
| S-06 Trusselsmodel og uafhængig gennemgang | 🟡 | Modellen er skrevet, og vi har selv læst koden: 6 huller er rettet, se `docs/security-review.md`. **Ingen udefra har gennemgået koden** |
| S-07 Parsere og politikker fuzzes | ✅ | Fire mål i `fuzz/`, over en million forsøg her uden fejl |
| S-08 Procedure for sårbarheder | ✅ | `SECURITY.md`. Den private kanal skal slås til på GitHub |

### Brugervenlighed

| Krav | Status | Hvordan det er afprøvet |
| --- | --- | --- |
| U-01 Første svar på under 5 minutter | 🟡 | 2 minutter og 14 sekunder her: 1:42 til at bygge kommandoen og 0:32 fra `scafra new` til det første svar. Målt af en maskine, ikke af et menneske, og Rust var installeret |
| U-02 CRUD med database, login og test på under 30 minutter | 🟡 | `scafra new --kind crud` laver det hele, og testene består. Tiden for et menneske er ikke målt |
| U-03 Brugertest med 20 udviklere | ❌ | Kræver rigtige mennesker |
| U-04 De 30 hyppigste fejl har låst tekst og løsningsforslag | ✅ | `crates/scafra/tests/mistakes` med 32 fejl, og testprojekterne for grafen i `crates/scafra-build` |
| U-05 VS Code og RustRover | 🟡 | `scripts/check-editor.sh`: rust-analyzer, som VS Code bruger, finder ingen falske fejl i koden fra guiden, bortset fra en kendt i skabeloner med Askama. **Ikke prøvet i RustRover** |
| U-06 Kode til samme opgave | ✅ | `scripts/count-guides.py`: Scafra fylder cirka halvt så meget som Spring Boot |

### Dokumentation

| Krav | Status | Hvordan det er afprøvet |
| --- | --- | --- |
| DOC-01 Hjemmeside med vejledning, opgaver, reference og forklaringer | ✅ | `scripts/build-docs.py` laver siden med alle offentlige typer |
| DOC-02 Alle kodeeksempler kompileres i CI | ✅ | `tests/guide` har al Rust-kode fra `docs/guide.md` og består. `scripts/guide-code.py --check` stopper, når teksten og koden er forskellige |
| DOC-03 Tre referenceapplikationer | ✅ | `examples/`: mikroservices, monolit, flere moduler og webshop, alle med tests i CI |
| DOC-04 Dokumentation til AI-værktøjer | ✅ | `docs/llms.txt`, og `AGENTS.md` i hvert nyt projekt |
| DOC-05 Engelsk er hovedsproget | ✅ | |

### Kompatibilitet

| Krav | Status | Hvordan det er afprøvet |
| --- | --- | --- |
| K-01 Mindste og nyeste Rust | ✅ | Bygget på 1.94 og testet på 1.97 og 1.101 |
| K-02 Linux, Linux på ARM64, macOS og Windows | 🟡 | Linux x86_64 er kørt helt. ARM64 er kørt i en emulator, og Windows i Wine, på nær de tests, der starter Cargo. Koden til macOS er godkendt af compileren, men **aldrig kørt**, og Kafka er ikke med. Rigtige maskiner står i CI |
| K-03 `cargo-semver-checks` | ✅ | `scripts/check-semver.sh`, også i CI. Mod rc.1 fandt den en ny variant i en enum, som ville bryde en applikation, så enums, der kan vokse, er nu `#[non_exhaustive]` |
| K-04 Mindst 18 måneders sikkerhedsrettelser | 🟡 | Et løfte, som ejeren af projektet skal give ved udgivelsen |
| K-05 Hver feature bygges alene og sammen | ✅ | `scripts/check-features.sh` over alle 45 pakker |
| K-06 Testdækning på mindst 85 % | ✅ | `scripts/coverage.sh`: kerne 92 %, data 88 %, sikkerhed 94 %, sessioner 91 %, nøgler 92 %, login hos en udbyder 87 % |

## Ændrede forventninger fra 0.1

Disse gamle tests er ændret, fordi kravspecifikationen beder om noget andet:

- En ugyldig værdi giver nu en samlet liste over fejl og ikke kun den første.
- En valideringsfejl nævner hele nøglen, for eksempel `required.secret`.
- Fejl sendes som `application/problem+json`.
- En ressource får resten af den fælles tidsfrist ved nedlukning.
- Teksten i en intern fejl må stå i loggen, men kun på niveauet `debug`.
- Fulde stier og typer fra andre pakker er tilladt i grafen.

## Sådan er der testet

- Hele testpakken består på Rust 1.101, også databasetests mod PostgreSQL 16,
  MySQL 8.4 og SQLite, tests mod Redis, Kafka, NATS, RabbitMQ, Keycloak og et
  S3-lager, og tests, der genererer, bygger og starter projekter.
- `clippy` og `cargo fmt --check` består.
- `benchmarks/soak.py` i 11 minutter: 27 millioner forespørgsler, mens databasen
  lukkede alle forbindelser og blev genstartet. 32 fejlede, og hukommelsen gik fra
  7,6 til 8,0 MB.
- GitHub-workflows er skrevet, men de er ikke kørt.

## Det kræver andre

To mål for ydelse er ikke nået, og dem kan vi selv arbejde videre med: de små svar
når 88 % og login 82 % af rå Axum, hvor målet er 95 %, og første bygning tager 42
til 61 sekunder, hvor målet er 60. Resten kræver andre:

1. **En uafhængig gennemgang af sikkerheden.** Vores egen fandt 6 huller, så en
   fremmed finder sikkert flere.
2. **Kørsler på rigtige maskiner** med macOS, Windows og ARM64. De starter af sig
   selv, når koden ligger på GitHub.
3. **En udgivelse på GitHub og crates.io**, så signering, proveniens og færdige filer
   bliver lavet, og `scafra` kan installeres med én kommando.
4. **Brugertest med 20 udviklere** og en prøve i RustRover.
5. **Et løfte om sikkerhedsrettelser** i mindst 18 måneder. Det er ejerens beslutning.
6. **En prøve mod rigtige konti** hos Azure, Google Cloud, Anthropic og OpenAI, og mod
   en rigtig Active Directory og Entra ID, hvis nogen skal bruge dem.
