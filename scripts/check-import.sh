#!/usr/bin/env bash
# `scafra db import` reads the databases in tests/import, and what it writes
# compiles and finds the rows. Names of databases choose: sqlite, postgres,
# mysql. The last two need `psql` or `mysql`, and
# SCAFRA_TEST_DATABASE_URL or SCAFRA_TEST_MYSQL_URL.
set -euo pipefail
repository="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
scafra="${CHECK_CLI:-}"
if [ -z "$scafra" ]; then
    (cd "$repository" && cargo build --quiet -p scafra-cli)
    scafra="$repository/target/debug/scafra"
fi
for kind in "${@:-sqlite}"; do
    old="$repository/tests/import/$kind.sql"
    cd "$work"
    "$scafra" new "old$kind" --kind web --features "$kind" >/dev/null
    cd "old$kind"
    [ -z "${CARGO_LOCK:-}" ] || cp "$CARGO_LOCK" Cargo.lock
    case "$kind" in
        sqlite)
            url=sqlite://old.db
            python3 -c "import sqlite3, sys; sqlite3.connect('old.db').executescript(open(sys.argv[1]).read())" "$old"
            ;;
        postgres)
            url="${SCAFRA_TEST_DATABASE_URL%/*}/scafra_old"
            psql -q "$SCAFRA_TEST_DATABASE_URL" -c 'drop database if exists scafra_old' -c 'create database scafra_old'
            psql -q "$url" -v ON_ERROR_STOP=1 -f "$old"
            ;;
        mysql)
            url="${SCAFRA_TEST_MYSQL_URL%/*}/scafra_old"
            server="$(python3 -c 'import sys, urllib.parse as u; a = u.urlsplit(sys.argv[1]); print(f"-h{a.hostname} -P{a.port or 3306} -u{a.username} -p{a.password}")' "$url")"
            # shellcheck disable=SC2086
            mysql $server -e 'drop database if exists scafra_old; create database scafra_old'
            # shellcheck disable=SC2086
            mysql $server scafra_old <"$old"
            ;;
    esac
    SCAFRA_DATA_URL="$url" "$scafra" db import
    mkdir -p migrations
    cp "$old" migrations/0001_old.sql
    cp "$repository/tests/import/test_$kind.rs" src/old_test.rs
    echo 'mod old_test;' >>src/main.rs
    "$scafra" add test >/dev/null
    "$scafra" add jobs >/dev/null
    cargo test --quiet
done
