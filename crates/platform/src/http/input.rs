//! Request body limits and decoding shared by native and compatibility routes.
use axum::{
    Json,
    body::{self, Body, Bytes},
    extract::{FromRequest, Request},
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::{
    Problem,
    auth::{check_encoding, json_problem},
};

#[derive(Clone, Copy)]
pub(super) struct BodyBudget(pub(super) usize);

/// Axum applies the router's DefaultBodyLimit to a typed Json extractor.
/// In particular, do not build a second generic JSON tree for credentials.
pub(super) async fn typed_input<T: DeserializeOwned>(request: Request) -> Result<T, Problem> {
    check_encoding(request.headers())?;
    let Json(input) = Json::<T>::from_request(request, &())
        .await
        .map_err(json_problem)?;
    Ok(input)
}

pub(super) async fn bytes(body: Body, limit: usize) -> Result<Bytes, Problem> {
    body::to_bytes(body, limit).await.map_err(|error| {
        if std::error::Error::source(&error)
            .is_some_and(|e| e.is::<http_body_util::LengthLimitError>())
        {
            Problem::TooLarge
        } else {
            Problem::Invalid
        }
    })
}

/// Receipts, event digests and plugin manifests also need the submitted JSON
/// (including omitted vs. explicit null fields). Decode the contract first,
/// so duplicate known fields cannot disappear during normalization.
pub(super) async fn with_body<T: DeserializeOwned>(
    request: Request,
) -> Result<(T, Value), Problem> {
    check_encoding(request.headers())?;
    let (parts, body) = request.into_parts();
    let limit = parts
        .extensions
        .get::<BodyBudget>()
        .map_or(262_144, |budget| budget.0);
    let bytes = bytes(body, limit).await?;
    let Json(fields) =
        Json::<T>::from_request(Request::from_parts(parts, bytes.clone().into()), &())
            .await
            .map_err(json_problem)?;
    let value = serde_json::from_slice(&bytes).map_err(|_| Problem::Invalid)?;
    Ok((fields, value))
}

#[cfg(test)]
mod tests {
    use axum::http::header;
    use serde::Deserialize;

    use super::*;

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Command {
        count: u32,
        optional: Option<String>,
    }

    fn request(text: &'static str) -> Request {
        Request::builder()
            .header(header::CONTENT_TYPE, "application/json")
            .extension(BodyBudget(48))
            .body(Body::from(text))
            .unwrap()
    }

    #[tokio::test]
    async fn duplicate_fields_and_wrong_types_are_rejected_on_both_paths() {
        for body in [
            r#"{"count":1,"count":2}"#,
            r#"{"count":"bad"}"#,
            r#"{"count":1,"extra":false}"#,
        ] {
            assert!(matches!(
                typed_input::<Command>(request(body)).await,
                Err(Problem::InvalidFields)
            ));
            assert!(matches!(
                with_body::<Command>(request(body)).await,
                Err(Problem::InvalidFields)
            ));
        }
        let mut compressed = request("{}");
        compressed
            .headers_mut()
            .insert(header::CONTENT_ENCODING, "gzip".parse().unwrap());
        assert!(matches!(
            typed_input::<Command>(compressed).await,
            Err(Problem::Unsupported)
        ));
    }

    #[tokio::test]
    async fn canonical_input_keeps_null_distinct_from_omission() {
        let (input, omitted) = with_body::<Command>(request(r#"{"count":7}"#))
            .await
            .unwrap();
        let (_, null) = with_body::<Command>(request(r#"{"count":7,"optional":null}"#))
            .await
            .unwrap();
        assert_eq!(input.count, 7);
        assert!(input.optional.is_none());
        assert_ne!(omitted, null);
        assert!(matches!(
            with_body::<Command>(request(
                r#"{"count":7,"optional":"abcdefghijklmnopqrstuvwxyz"}"#
            ))
            .await,
            Err(Problem::TooLarge)
        ));
    }
}
