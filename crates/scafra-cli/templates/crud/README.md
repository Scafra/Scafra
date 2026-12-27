# {{NAME}}

A Scafra API with PostgreSQL.

```bash
cargo run
```

`cargo run` starts PostgreSQL in a container, creates the table and restarts
when you change a file. It needs Docker or Podman, or a database of your own in
`SCAFRA_DATA_URL`. In another
terminal:

```bash
curl -H "Authorization: Bearer dev-token" \
     -H "Content-Type: application/json" \
     -d '{"title": "Try Scafra"}' http://127.0.0.1:8080/tasks

curl -H "Authorization: Bearer dev-token" http://127.0.0.1:8080/tasks
```

The API page is on <http://127.0.0.1:8080/docs>.

| Task | Command |
|---|---|
| Run the tests, without a database | `cargo test` |
| Add another table with routes and tests | `scafra generate resource note text:string` |
| Empty the database and create it again | `scafra db reset` |
| See why a part was chosen | `scafra explain TaskService` |
| See the code Scafra writes | `scafra expand` |
| Update the database before a release | `SCAFRA_PROFILE=production {{NAME}} migrate` |

`src/tasks.rs` has the table, the queries and the routes. Every route needs a
signed-in user until you add `#[public]`. In production the application does not
start before `SCAFRA_DATA_URL` and a way to sign in are set.
