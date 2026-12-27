#!/usr/bin/env bash
# Builds the applications as their own guides say for production.
#
#     bash benchmarks/build.sh [name ...]
#
# Needs Rust, JDK 25 with Maven, .NET SDK 10, Composer and a `frankenphp` of
# https://github.com/php/frankenphp/releases (the build for glibc). The Java
# applications run once under load, because their AOT cache is recorded then:
# that takes PostgreSQL and `wrk`, as run.py does.
set -euo pipefail
cd "$(dirname "$0")"
[ $# -gt 0 ] || set -- axum scafra spring quarkus micronaut aspnet-core laravel symfony

rust() {
    cargo build --release --manifest-path "$1/Cargo.toml" --target-dir "${CARGO_TARGET_DIR:-../target/bench}"
}

maven() {
    (cd "$1" && mvn -q -DskipTests clean package)
}

record() {
    rm -f "$1/app.aot"
    python3 run.py --record "$1"
}

for name in "$@"; do
    echo "== $name"
    case "$name" in
        axum | scafra) rust "$name" ;;
        spring)
            maven spring
            (cd spring && rm -rf run && java -Djarmode=tools -jar target/app.jar extract --destination run)
            record spring
            ;;
        quarkus)
            maven quarkus
            record quarkus
            ;;
        micronaut)
            maven micronaut
            (cd micronaut && mvn -q dependency:copy-dependencies -DincludeScope=runtime -DoutputDirectory=target/lib)
            record micronaut
            ;;
        aspnet-core) dotnet publish -c Release -o aspnet-core/publish -v quiet aspnet-core/bench.csproj ;;
        laravel)
            (
                cd laravel
                mkdir -p bootstrap/cache storage/logs storage/framework/{cache/data,sessions,views}
                composer install -q --no-dev --no-scripts --classmap-authoritative --ignore-platform-req=php
                cp vendor/laravel/octane/src/Commands/stubs/frankenphp-worker.php public/
                frankenphp php-cli artisan package:discover --quiet
            )
            ;;
        symfony)
            (cd symfony && composer install -q --no-dev --no-scripts --classmap-authoritative --ignore-platform-req=php)
            ;;
        *) echo "there is no application $name" >&2 && exit 1 ;;
    esac
done
