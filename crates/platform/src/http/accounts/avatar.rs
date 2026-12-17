use std::io::Cursor;

use axum::{
    Json, Router,
    extract::{Path, Request, State, rejection::PathRejection},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use image::{ImageFormat, ImageReader, Limits, codecs::jpeg::JpegEncoder};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::Connection;
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::{Api, Problem, id};
use crate::{
    http::{
        auth::{check_encoding, single_header},
        geetest,
        input::typed_input,
    },
    pg,
};

const SIZE: u32 = 256;
const MAX_BYTES: usize = 131_072;
static DECODERS: Semaphore = Semaphore::const_new(2);

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/me/avatar/authorize", post(authorize))
        .route("/api/v1/me/avatar", put(save).delete(remove))
        .route("/api/v1/me/avatar/{avatar_id}", get(load))
}

fn sanitize(bytes: &[u8]) -> Result<Vec<u8>, Problem> {
    let bad_image = Problem::Domain(
        StatusCode::UNPROCESSABLE_ENTITY,
        "INVALID_AVATAR",
        "请上传 256 × 256 像素的 JPEG 头像",
    );
    let mut limits = Limits::default();
    limits.max_image_width = Some(SIZE);
    limits.max_image_height = Some(SIZE);
    limits.max_alloc = Some(4 * 1024 * 1024);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Jpeg);
    reader.limits(limits);
    let image = reader.decode().map_err(|_| bad_image)?;
    if image.width() != SIZE || image.height() != SIZE {
        return Err(bad_image);
    }
    // Re-encode just the decoded pixels. Never serve the uploaded container,
    // attached EXIF data, or any trailing data.
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 90)
        .encode_image(&image.into_rgb8())
        .map_err(|_| bad_image)?;
    if jpeg.len() > MAX_BYTES {
        return Err(Problem::TooLarge);
    }
    Ok(jpeg)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Authorization {
    geetest: Option<geetest::Proof>,
}

// A separate JSON request contains only the verification result, no image.
async fn authorize(State(api): State<Api>, request: Request) -> Result<Json<Value>, Problem> {
    let headers = request.headers().clone();
    let input = typed_input::<Authorization>(request).await?;
    let (conn, principal, _) = api.authenticate(&headers, true, false).await?;
    drop(conn);
    let token = api.authorize_avatar(&principal, input.geetest).await?;
    Ok(Json(json!({"upload_token":token})))
}

async fn save(State(api): State<Api>, request: Request) -> Result<Json<Value>, Problem> {
    let (parts, body) = request.into_parts();
    check_encoding(&parts.headers)?;
    if single_header(&parts.headers, header::CONTENT_TYPE)? != Some("image/jpeg") {
        return Err(Problem::Unsupported);
    }
    let (mut conn, principal, _) = api.authenticate(&parts.headers, true, false).await?;
    let token = single_header(
        &parts.headers,
        header::HeaderName::from_static("x-avatar-upload"),
    )?;
    // Consume before polling the upload stream or allocating a decoder. Even
    // an invalid JPEG cannot be retried with the same grant.
    geetest::consume_avatar(&mut conn, &principal, token).await?;
    drop(conn);
    let jpeg = read_jpeg(&api, body).await?;
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &parts.headers, &principal).await?;
    let avatar_id: Uuid = sqlx::query_scalar(
        "INSERT INTO account_avatars(user_id,jpeg) VALUES($1,$2)
         ON CONFLICT (user_id) DO UPDATE SET avatar_id=excluded.avatar_id,jpeg=excluded.jpeg
         RETURNING avatar_id",
    )
    .bind(principal.user_id)
    .bind(jpeg)
    .fetch_one(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(json!({"avatar_id":avatar_id})))
}

pub(super) async fn read_jpeg(api: &Api, body: axum::body::Body) -> Result<Vec<u8>, Problem> {
    let bytes =
        crate::http::input::bytes(body, api.runtime.config().body_limit.min(MAX_BYTES)).await?;
    let permit = DECODERS
        .acquire()
        .await
        .map_err(|_| Problem::Unavailable("avatar"))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        sanitize(&bytes)
    })
    .await
    .map_err(|_| Problem::Unavailable("avatar"))?
}

async fn load(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, Problem> {
    let avatar = id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let jpeg: Vec<u8> =
        sqlx::query_scalar("SELECT jpeg FROM account_avatars WHERE user_id=$1 AND avatar_id=$2")
            .bind(principal.user_id)
            .bind(avatar)
            .fetch_optional(&mut *conn)
            .await
            .map_err(pg::Error::from)?
            .ok_or(Problem::Missing)?;
    Ok(jpeg_response(jpeg))
}

pub(in crate::http) fn jpeg_response(jpeg: Vec<u8>) -> Response {
    (
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        jpeg,
    )
        .into_response()
}

async fn remove(State(api): State<Api>, headers: HeaderMap) -> Result<StatusCode, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    sqlx::query("DELETE FROM account_avatars WHERE user_id=$1")
        .bind(principal.user_id)
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn jpeg(w: u32, h: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        JpegEncoder::new(&mut bytes)
            .encode_image(&image::RgbImage::new(w, h))
            .unwrap();
        bytes
    }
    #[test]
    fn only_a_bounded_square_jpeg_is_kept() {
        for bytes in [
            vec![],
            b"not an image".to_vec(),
            jpeg(1, 1),
            jpeg(256, 255),
            jpeg(257, 256),
        ] {
            assert!(sanitize(&bytes).is_err());
        }
        let mut bytes = jpeg(SIZE, SIZE);
        let expected = sanitize(&bytes).unwrap();
        bytes.extend_from_slice(b"private metadata");
        assert_eq!(sanitize(&bytes).unwrap(), expected);
        assert!(expected.len() <= MAX_BYTES);
    }
}
