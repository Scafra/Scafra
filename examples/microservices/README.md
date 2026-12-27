# A catalog and an order service

Two services with a database each. `orders` asks `catalog` to reserve products.

```bash
cargo test                      # both, without a network between them
(cd catalog && cargo run)       # http://127.0.0.1:8081/docs
(cd orders && cargo run)        # http://127.0.0.1:8082/docs, in another terminal
```

```bash
curl localhost:8082/orders -H 'authorization: Bearer only-for-development' \
  -H 'content-type: application/json' \
  -d '{"customer":"ada@example.com","lines":[{"product_id":1,"quantity":2}]}'
curl localhost:8081/products/1  # there are two fewer
```

**Now stop the catalog and order again.** The order is accepted and is `pending`.
Start the catalog, and within twenty seconds the order is `confirmed`:

```bash
curl localhost:8082/orders -H 'authorization: Bearer only-for-development'
```

| What can go wrong | What happens | Where |
| --- | --- | --- |
| The catalog is down or slow | The order is saved first. A job asks again | `orders/src/orders.rs` |
| The answer is lost after the products were reserved | The order chooses the id of the reservation, so asking twice reserves once | `catalog/src/reservations.rs` |
| A slow copy of the first request comes after the release | A released id is never used again | `catalog/src/reservations.rs` |
| The catalog adds a field, or changes its code | Nothing: the services share no code, and unknown fields are ignored | `orders/src/catalog.rs` |

`scafra add telemetry` in both follows an order from one service into the other.

## Production

Start each with `SCAFRA_PROFILE=production`, `SCAFRA_DATA_URL` and
`SCAFRA_SECURITY_BEARER_TOKEN`. `orders` also needs `SCAFRA_CLIENTS__CATALOG__URL`
and `SCAFRA_CLIENTS__CATALOG__BEARER`. Run `catalog migrate` and `orders migrate` before a new
version. `scafra package` in each folder builds an image.
