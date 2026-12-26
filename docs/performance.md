# Performance

One small application was written in nine ways, each as the guide of that
framework says, and measured under the same load on the same machine. The code
is in [`benchmarks/`](../benchmarks/README.md), so that you can repeat it and
correct it. The numbers of this run are in
[`results.json`](../benchmarks/results.json).

## In short

- Among the frameworks, Scafra had the highest median in five of six tasks: small
  answers, writing, HTML, login and the mix, with 1.1 to 2.1 times as many requests
  as the next one.
- **For one row from the database it is a draw with Quarkus**, whose median is 0.3 %
  higher. The mix is close too: in one of three rounds Quarkus was faster than
  Scafra.
- **Bare Axum is faster where nothing but the framework works.** Scafra reaches 88 %
  of it for `json` and 82 % for `login`. The goal is 95 %, so it is not reached.
  What the difference buys is a request id, a log line, metrics, limits for time and
  size, and safe headers. Axum with the same protections from `tower-http` is slower
  than Scafra in all six.
- Scafra holds 15 MB after the load, where the Java frameworks hold more than 300.

| Task | Scafra | The fastest other framework | Scafra against it | Against Axum by hand | Against Axum with the same protections |
| --- | ---: | --- | ---: | ---: | ---: |
| `json` | 167,263 | Quarkus, 115,389 | 1.45 times | 88 % | 154 % |
| `read` | 38,138 | Quarkus, 38,254 | 1.00 times | 125 % | 153 % |
| `write` | 22,001 | Micronaut, 18,656 | 1.18 times | 124 % | 174 % |
| `page` | 31,291 | Quarkus, 23,223 | 1.35 times | 122 % | 158 % |
| `login` | 164,754 | ASP.NET Core, 78,052 | 2.11 times | 82 % | 186 % |
| `mixed` | 35,686 | Quarkus, 31,780 | 1.12 times | 171 % | 136 % |

## Requests per second

The highest is bold. `json` is a small answer, `read` one row, `write` changes a
row, `page` is 20 rows as HTML, `login` checks a JWT, and `mixed` is all of them.

| Application | `json` | `read` | `write` | `page` | `login` | `mixed` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| **Scafra** | 167,263 | 38,138 | **22,001** | **31,291** | 164,754 | **35,686** |
| Quarkus | 115,389 | **38,254** | 18,489 | 23,223 | 35,575 | 31,780 |
| Axum with the same protections | 108,737 | 24,950 | 12,635 | 19,824 | 88,410 | 26,296 |
| Axum, written by hand | **189,059** | 30,524 | 17,694 | 25,705 | **201,744** | 20,860 |
| ASP.NET Core | 110,098 | 27,338 | 14,704 | 17,627 | 78,052 | 23,613 |
| Micronaut | 74,963 | 25,738 | 18,656 | 6,873 | 38,127 | 17,082 |
| Spring Boot | 22,156 | 18,384 | 15,413 | 7,041 | 23,630 | 13,033 |
| Symfony on FrankenPHP | 7,635 | 5,310 | 3,110 | 4,752 | 5,117 | 4,228 |
| Laravel Octane | 2,598 | 1,889 | 1,473 | 1,725 | 2,415 | 1,862 |

### Where the time goes

`wrk` can be what limits the highest numbers above, so Scafra and bare Axum were
also measured with one core for the application and two for `wrk`. Then the
application is the limit, and the time of its processor can be divided by the
requests. This is another run, so only compare within this table.

| | `json` | `login` | `json` for each request | `login` for each request |
| --- | ---: | ---: | ---: | ---: |
| Axum, written by hand | 98,145 | 81,109 | 10.4 µs | 12.5 µs |
| Scafra | 73,492 | 68,389 | 13.8 µs | 14.8 µs |
| Scafra that remembers no tokens | | 49,654 | | 20.2 µs |

Scafra uses about 3 µs more around **every** request, for what is listed under "In
short". On a request that asks a database it disappears.

**The number for `login` is the best case.** Scafra remembers tokens whose signature
it has checked, and this load sends the same token every time. A client that calls
often with one token is like that. A token that comes for the first time costs what
the last row shows, as does every token with `security.jwt.remember: 0`. The other
applications check the signature each time, as their guides set them up.

How many requests arrive together also counts. With one core for `wrk` instead of
two, bare Axum used 4.8 µs for `json` and Scafra 14.0, because Axum then answered
many in one go.

## The slowest of a hundred answers

The 99th percentile in milliseconds with 64 connections. Lower is better.

| Application | `json` | `read` | `write` | `page` | `login` | `mixed` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| **Scafra** | 0.69 | **4.01** | **5.66** | **3.88** | 0.64 | **4.34** |
| Quarkus | 6.28 | 4.23 | 7.01 | 7.47 | 7.74 | 6.85 |
| Axum with the same protections | 1.07 | 5.56 | 8.64 | 6.69 | 1.35 | 5.67 |
| Axum, written by hand | **0.41** | 4.78 | 6.43 | 5.68 | **0.49** | 6.29 |
| ASP.NET Core | 1.42 | 4.41 | 7.05 | 6.47 | 1.68 | 5.69 |
| Micronaut | 5.66 | 8.64 | 8.42 | 20.32 | 6.05 | 11.76 |
| Spring Boot | 7.04 | 11.81 | 13.15 | 21.80 | 5.49 | 17.11 |
| Symfony on FrankenPHP | 19.63 | 19.55 | 28.64 | 20.18 | 25.01 | 24.29 |
| Laravel Octane | 41.95 | 42.33 | 59.25 | 44.07 | 46.32 | 45.60 |

## Start and memory

| Application | First answer | Memory before | Memory after |
| --- | ---: | ---: | ---: |
| Axum, written by hand | 13 ms | 5 MB | 11 MB |
| **Scafra** | 18 ms | 10 MB | 15 MB |
| Axum with the same protections | 14 ms | 6 MB | 85 MB |
| ASP.NET Core | 446 ms | 90 MB | 131 MB |
| Symfony on FrankenPHP | 177 ms | 145 MB | 152 MB |
| Quarkus | 1,032 ms | 212 MB | 310 MB |
| Laravel Octane | 491 ms | 222 MB | 332 MB |
| Micronaut | 876 ms | 181 MB | 337 MB |
| Spring Boot | 1,705 ms | 233 MB | 359 MB |

"First answer" is from the start of the process to the first right answer, with
the pool of the database open. "Before" is a second later, and "after" is after
all the load. The memory of all processes of an application counts.

## What an application costs

`scripts/check-footprint.py` measures [`examples/orders`](../examples/orders) with
the feature `starter-api`: OpenAPI, PostgreSQL, JWT, health and the Dev UI.

| | Measured | Goal for 2.0 |
| --- | ---: | ---: |
| First debug build, from nothing | 42 to 61 s | under 60 s, **not always reached** |
| Debug build after a change | 1.0 to 1.4 s | under 2 s |
| The same with 200 components and 20 routes | 2.5 s | under 5 s |
| Release program | 13.0 MB | under 15 MB |
| First answer | 12 ms | under 20 ms |
| Memory at rest | 11 MB | under 15 MB |

The builds are measured with the profiles that `scafra new` writes. The first build
took 61 seconds one day and 42 the next, and rc.3 changed in the same way, so the
difference is how fast the virtual machine was and not Scafra. It
waits at the end for `sqlparser`, which checks SQL while compiling and takes 12
seconds. An application without a database does not have it.

## The long run

`benchmarks/soak.py` gave Scafra the mixed load for eleven minutes, about 27
million requests, on the same machine.

| What happened | Requests that failed | Right again after | Memory of its own |
| --- | ---: | ---: | ---: |
| 5 minutes of load | 0 of 14.3 million | | 7.7 MB |
| The database closed every connection | 13 of 509,282 | 0.02 s | 7.7 MB |
| The database restarted | 19 of 510,982 | 0.10 s | 7.9 MB |
| 6,000 clients left in the middle of a request | 0 of 687,184 | | 8.5 MB |
| 200 clients sent one byte a second | 0 of 604,516 | | 8.8 MB |
| 5 minutes of load again | 0 of 10.3 million | | 8.0 MB |

It had 7.6 MB after the warm-up and never more than 13.5 MB. Open files went from
25 to 26. While the database restarted, one of a hundred answers took 2.1 seconds
because it waited for a connection instead of failing. Eleven minutes do not show
what happens after weeks.

## How it was measured

- A virtual machine with four cores of an Intel Xeon at 2.30 GHz and 16 GB, Linux
  6.18. The application had two cores, `wrk` one, and PostgreSQL 16 what was left.
  All of it was on that machine, over loopback, without TLS.
- 64 connections. Each task ran 5 seconds to warm up and 8 seconds that count,
  in three rounds with another order in each. The numbers are the median.
  Between the rounds, the numbers of Scafra differed by up to 11 % and those of
  Quarkus by up to 19 %, so do not read anything into a difference that is smaller.
- `wrk` on one core reaches about 200,000 small answers a second. The highest
  numbers for `json` and `login` can be its limit.
- Before the load, each application had to answer right to all of it, and to
  wrong input and wrong tokens. A single wrong answer under load stops the run.
- Scafra and Axum were built with `lto = "fat"` and use mimalloc. The Java
  applications ran on JDK 25 with an AOT cache and 512 MB of heap, and Laravel and
  Symfony with four workers on FrankenPHP.
- Whoever made this comparison also made Scafra. The other applications follow
  their guides, but an expert in one of them can make it faster. A real
  application spends its time on its own work and its own database, where the
  differences are smaller than here.
