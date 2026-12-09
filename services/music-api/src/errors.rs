use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

// Every failure the sidecar surfaced as an HTTPException: FastAPI answers with
// `{"detail": <string|object>}`, and the renderer reads `detail.message`.
#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub body: Value,
}

impl ApiError {
    pub fn msg(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            body: json!({ "detail": message.into() }),
        }
    }

    pub fn code(status: StatusCode, code: &str, message: impl Into<String>) -> Self {
        Self {
            status,
            body: json!({ "detail": { "code": code, "message": message.into() } }),
        }
    }

    pub fn bad_id() -> Self {
        Self::code(StatusCode::BAD_REQUEST, "BAD_ID", "Invalid video id.")
    }

    pub fn internal(err: impl std::fmt::Display) -> Self {
        Self::msg(StatusCode::INTERNAL_SERVER_ERROR, err.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, axum::Json(self.body)).into_response()
    }
}

impl From<std::io::Error> for ApiError {
    fn from(err: std::io::Error) -> Self {
        ApiError::internal(err)
    }
}

// Port of `_classify`: raw extractor text is never shown; it becomes one of the
// three codes the desktop UI already understands.
pub fn classify(raw: &str) -> ApiError {
    let m = raw.to_lowercase();
    let unplayable = [
        "login",
        "sign in",
        "confirm your age",
        "age",
        "private",
        "deleted",
        "unavailable",
        "not available",
        "removed",
        "region",
        "blocked",
        "copyright",
    ];
    if unplayable.iter().any(|k| m.contains(k)) {
        return ApiError::code(
            StatusCode::NOT_FOUND,
            "UNPLAYABLE",
            "YouTube won't stream this track here (region-locked, removed, or login-walled). Try another.",
        );
    }
    if m.contains("429") || m.contains("too many") || m.contains("rate-limit") {
        return ApiError::code(
            StatusCode::TOO_MANY_REQUESTS,
            "THROTTLED",
            "YouTube throttled us. Wait a few seconds and retry.",
        );
    }
    let head: String = raw.chars().take(120).collect();
    ApiError::code(
        StatusCode::BAD_GATEWAY,
        "RESOLVE_FAILED",
        format!("Couldn't resolve a stream ({head}). Retry or pick another track."),
    )
}

// FastAPI's RequestValidationError body, reproduced for required query params.
pub fn validation_missing(field: &str) -> ApiError {
    ApiError {
        status: StatusCode::UNPROCESSABLE_ENTITY,
        body: json!({ "detail": [{ "type": "missing", "loc": ["query", field], "msg": "Field required" }] }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_unplayable() {
        let e = classify("android_music: Video unavailable");
        assert_eq!(e.status, StatusCode::NOT_FOUND);
        assert_eq!(e.body["detail"]["code"], "UNPLAYABLE");
    }

    #[test]
    fn classifies_throttled() {
        let e = classify("HTTP Error 429: Too Many Requests");
        assert_eq!(e.status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(e.body["detail"]["code"], "THROTTLED");
    }

    #[test]
    fn classifies_misc() {
        let e = classify("web_music: no usable format");
        assert_eq!(e.status, StatusCode::BAD_GATEWAY);
        assert!(e.body["detail"]["message"]
            .as_str()
            .unwrap()
            .starts_with("Couldn't resolve a stream (web_music: no usable format)"));
    }

    #[test]
    fn string_detail_shape() {
        let e = ApiError::msg(StatusCode::NOT_FOUND, "Not saved offline.");
        assert_eq!(e.body, json!({"detail": "Not saved offline."}));
    }
}
