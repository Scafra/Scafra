//! No address and no method leads past the guard of a route.
#![no_main]
use axum::{body::Body, http::Request};
use libfuzzer_sys::fuzz_target;
use scafra_fuzz::{send, INSIDE};

fuzz_target!(|input: (&str, &str, Option<&str>)| {
    let (method, address, accept) = input;
    let mut request = Request::builder().method(method).uri(address);
    if let Some(accept) = accept {
        request = request.header("accept", accept).header("x-forwarded-for", accept);
    }
    // What is no request never reaches an application.
    let Ok(request) = request.body(Body::empty()) else {
        return;
    };
    assert!(!send(request).contains_key(INSIDE), "{method} {address} came in without a login");
});
