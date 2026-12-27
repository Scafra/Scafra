//! A form with files is read or refused, and the name of a file cannot write
//! headers.
#![no_main]
use axum::{body::Body, http::Request};
use libfuzzer_sys::fuzz_target;
use scafra_fuzz::send;

fuzz_target!(|body: &[u8]| {
    let request = Request::post("/forms")
        .header("content-type", "multipart/form-data; boundary=x")
        .body(Body::from(body.to_vec()))
        .expect("a request");
    let headers = send(request);
    if let Some(name) = headers.get("content-disposition") {
        let name = name.to_str().expect("only visible ASCII");
        assert!(name.starts_with("attachment; filename=\""), "{name}");
        assert_eq!(name.matches('"').count(), 2, "{name}");
    }
});
