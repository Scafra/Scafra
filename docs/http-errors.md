# Errors in answers

Errors are `application/problem+json`, as described by
[RFC 9457](https://www.rfc-editor.org/rfc/rfc9457.html):

```json
{"type":"about:blank","title":"Internal Server Error","status":500,
 "code":"internal_error","traceId":"56ba86eee0b6fdfb5851ee9fc921692a"}
```

A client looks at the status and at `code`, which stay the same. `detail` is an
explanation for people and may change. The trace id is also in the log and in the
header `x-request-id`.

## The codes of Scafra

| What happened | Status | `code` |
| --- | --- | --- |
| The thing does not exist | 404 | `not_found` |
| A value breaks a rule | 400 | `validation_error`, with `errors` |
| The body is not JSON | 400 | `invalid_json` |
| The JSON does not fit the type | 422 | `validation_error` |
| Wrong or missing content type | 415 | `unsupported_media_type` |
| The body is larger than allowed | 413 | `payload_too_large` |
| No login, or one that is not valid | 401 | `unauthorized`, with `WWW-Authenticate` |
| The role or scope is missing | 403 | `forbidden` |
| The answer took too long | 504 | `request_timeout` |
| Something failed inside | 500 | `internal_error` |

A path that no route has gives 404, and a method that the path does not have
gives 405 with `Allow`. With `security.hide_unauthorized: true` the answers 401
and 403 become an empty 404, so nobody learns that the address exists.

Validation errors have one entry for each field:

```json
{"code":"validation_error","detail":"request validation failed",
 "errors":[{"code":"length","field":"name","message":"must have length 1 to 200"}],
 "status":400,"title":"Bad Request","type":"about:blank"}
```

## Errors of your own

```rust,ignore
#[derive(Debug, Problem)]
pub enum OrderError {
    #[problem(status = 404, code = "order_not_found")]
    Missing,
    #[problem(status = 409, code = "sold_out", detail = "There are no more of these.")]
    SoldOut,
    #[problem(from)]
    Other(AppError),
}

#[post("/orders")]
async fn order(orders: Arc<OrderService>, Valid(input): Valid<Json<NewOrder>>) -> Result<Created<Order>, OrderError> {
    Ok(Created::new(orders.place(input).await?))
}
```

A type that implements the `IntoResponse` of Axum works as well. `AppError` has
the common cases: `NotFound`, `Forbidden`, `public_validation("...")` and
`internal(error)`.

## What a client never sees

- The text of an internal error. `AppError::internal(error)` answers
  `internal_error`; the log has the kind of failure and the trace id.
- The text in `AppError::Validation(text)`. Use
  `AppError::public_validation("...")` for a text that you want to show, and do
  not put values from the outside in it.
- Why a login was refused. Missing, wrong and expired credentials get the same
  answer.

Debug builds do not show more than release builds.

## A login of your own

An answer with 401 must say how to log in. Scafra adds that to its own. In yours,
choose it:

```rust,ignore
AppError::Unauthorized(AuthenticationChallenge::bearer())
AppError::Unauthorized(AuthenticationChallenge::basic("Orders")?)
```

## Limits

- A body may be 1 MiB (`server.max_request_body_bytes`). Raise it for one route
  with `#[limits(body = "30MB")]`.
- A request may take 30 seconds (`server.timeout`). The work is dropped when the
  time is out. What it did in other systems stays, and code that blocks a thread
  cannot be stopped.
- A failure after the answer has begun ends the connection, because the status
  has been sent.

## The format of 0.1

`server.error_format: legacy` sends `application/json` with two fields, as 0.1
did. The statuses and codes are the same.

```json
{"code":"internal_error","message":"internal server error"}
```
