# {{NAME}}

A command line tool with Scafra.

```bash
cargo run -- Ada --times 2
cargo run -- Ada --greeting.word=Hi   # replaces a setting
```

What the program prints is the answer. The log goes to the standard error, and
shows warnings and errors until you set `logging.level`.

`scafra add postgres` adds a database, and `scafra explain config` shows every
setting.
