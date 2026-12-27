# {{NAME}}

A Scafra program that works in the background, without a web server.

```bash
cargo run
```

`cargo run` restarts when you change a file. Ctrl-C, or SIGTERM from a container
platform, stops the program: functions with `#[on_shutdown]` run, and
connections are closed.

`scafra add postgres` adds a database, and `scafra generate job clean-up` adds
work that is repeated.
