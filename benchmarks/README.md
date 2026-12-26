# One application in seven frameworks

The same small application, written as the guide of each framework says, under
the same load on the same machine. The results are in
[docs/performance.md](../docs/performance.md), also where Scafra loses.

| Scenario | Request | Work |
| --- | --- | --- |
| `json` | `GET /json/Ada` | an answer in JSON |
| `read` | `GET /products/{id}` | one row of 10,000 |
| `write` | `PUT /products/{id}/stock` | reads and checks JSON, changes a row, answers with it |
| `page` | `GET /page` | 20 rows in a page of HTML, with escaping |
| `login` | `GET /me` | checks the signature and the times of a JWT, and a role |
| `mixed` | all of them | 50 % read, 20 % page, 15 % login, 10 % write, 5 % json |

`run.py` first asks each application for all of it, with wrong input and wrong
tokens too, and stops when an answer differs. It stops as well when one request
fails under load. The order of the applications changes in each round, and the
median of the rounds counts.

## Run it

```sh
createdb bench && psql bench -f benchmarks/schema.sql
export DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/bench
bash benchmarks/build.sh
python3 benchmarks/run.py --app-cores 0,1 --load-cores 2
```

`build.sh` says at the top what it needs. `run.py --only scafra,quarkus --rounds 1
--seconds 3` gives a first impression.

## Who is in it

| Name | What it is |
| --- | --- |
| `axum` | written by hand with Axum and SQLx, and **without** what frameworks add: no log, no request id, no limits, no metrics |
| `axum-layers` | the same program with the protections that Scafra has from the start, made of the layers in `tower-http` |
| `scafra` | what `scafra new` makes, with its standard protections |
| `spring` | Spring Boot 4.2 with MVC, virtual threads, `JdbcClient` and Thymeleaf |
| `quarkus` | Quarkus 4.0 with the reactive client for PostgreSQL and Qute |
| `micronaut` | Micronaut 5.2 with Data JDBC and Thymeleaf |
| `aspnet-core` | ASP.NET Core 10 with a minimal API, Npgsql and a Razor component |
| `laravel` | Laravel 13 with Octane on FrankenPHP |
| `symfony` | Symfony 8 in the worker mode of FrankenPHP, with DBAL |

Each has at most 16 connections to the database. The Java applications run on
JDK 25 with an AOT cache and `-Xmx512m`. The two in PHP have four workers, which
was faster here than two and than eight.

## What to know before you quote a number

- Everything runs on one machine and talks over loopback. PostgreSQL has a core
  of its own, the application two, and `wrk` one. `wrk` cannot ask for more than
  about 180,000 small answers a second there, so the fastest numbers for `json`
  and `login` may be the limit of `wrk` and not of the application.
- SQLx asks whether a connection is alive before each use. The Axum application
  does what the guide of SQLx says, and pays for it with a round trip. Scafra
  passes connections on between requests and asks only when one has been idle.
  Someone who turns it off in SQLx gets closer to Scafra, and has errors after
  the database has restarted.
- The people who know a framework best can make it faster than this. Changes
  that follow its own guide are welcome.

## The long run

`soak.py` has the mixed load for as long as you want, and meanwhile the database
closes every connection, the database restarts, 6,000 clients leave in the middle
of a request and 200 send one byte a second. It fails when an answer is wrong
afterwards, or when memory or open files are left behind.

```sh
python3 benchmarks/soak.py --seconds 3600 --restart "docker restart bench-postgres"
```
