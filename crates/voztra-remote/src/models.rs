//! Remote model listing with provider-specific pagination and deduplication.

use std::collections::HashSet;

use serde_json::Value;
use voztra_protocol::{EngineProfile, RemoteModel};

use crate::common::{
    RemoteError, build_http_client, is_gemini, parse_response_json, sanitize_error,
    validate_base_url,
};

/// Maximum number of pagination requests executed while listing remote models.
pub const MAX_MODEL_PAGES: usize = 100;

/// Fetches all models from `GET {base_url}/models`, preserving order and deduplicating by ID.
///
/// - Gemini protocols read `models[]` (`name`, `displayName`, `description`) with `pageToken`.
/// - OpenAI/custom protocols read `data[]` (`id`, `description`) with `after=<last_id>` while `has_more`.
pub async fn list_models(
    profile: &EngineProfile,
    api_key: &str,
) -> Result<Vec<RemoteModel>, RemoteError> {
    validate_base_url(&profile.base_url)?;
    let client = build_http_client(profile.protocol, api_key)?;
    let gemini = is_gemini(profile.protocol);
    let base_url = format!("{}/models", profile.base_url.trim_end_matches('/'));

    let mut result = Vec::new();
    let mut seen = HashSet::new();
    let mut next_param: Option<(&'static str, String)> = None;

    for _ in 0..MAX_MODEL_PAGES {
        let mut page_url = url::Url::parse(&base_url)
            .map_err(|_| RemoteError::Validation("URL base inválida.".to_string()))?;
        if let Some((key, value)) = next_param.take() {
            page_url.query_pairs_mut().append_pair(key, &value);
        }

        let response = client
            .get(page_url)
            .send()
            .await
            .map_err(|e| RemoteError::Protocol(sanitize_error(&e.to_string(), api_key)))?;
        let data = parse_response_json(response, api_key).await?;

        let list_key = if gemini { "models" } else { "data" };
        let items = data
            .get(list_key)
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        for item in items {
            let id_key = if gemini { "name" } else { "id" };
            let identifier = item.get(id_key).and_then(Value::as_str).unwrap_or("");
            if !identifier.is_empty() && seen.insert(identifier.to_string()) {
                let display_name = item
                    .get("displayName")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(identifier);
                let description = item
                    .get("description")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);
                result.push(RemoteModel {
                    id: identifier.to_string(),
                    name: display_name.to_string(),
                    description,
                });
            }
        }

        if gemini {
            if let Some(token) = data
                .get("nextPageToken")
                .and_then(Value::as_str)
                .filter(|t| !t.is_empty())
            {
                next_param = Some(("pageToken", token.to_string()));
                continue;
            }
            return Ok(result);
        }

        let has_more = data
            .get("has_more")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if has_more
            && let Some(last_id) = items
                .last()
                .and_then(|item| item.get("id"))
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
        {
            next_param = Some(("after", last_id.to_string()));
            continue;
        }
        return Ok(result);
    }

    Err(RemoteError::TooManyPages(MAX_MODEL_PAGES))
}
