//! Minimal client for LiteLLM's admin API (master-key authenticated).

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, thiserror::Error)]
pub enum LitellmError {
    #[error("HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("LiteLLM returned {status}: {body}")]
    Status { status: u16, body: String },
    #[error("LiteLLM response had no key")]
    MissingKey,
}

impl LitellmError {
    /// True when the gateway could not be reached at all (connection refused,
    /// DNS failure, timeout). Callers show the friendly "not reachable" message
    /// for these and keep the technical detail in the server log.
    pub fn is_unreachable(&self) -> bool {
        match self {
            LitellmError::Http(error) => error.is_connect() || error.is_timeout(),
            _ => false,
        }
    }
}

/// Prefix a LiteLLM model name or key alias with an instance namespace.
///
/// An empty prefix (the default) leaves the name unchanged. The prefix is not
/// applied twice when the name already carries it.
pub fn with_prefix(prefix: &str, base: &str) -> String {
    if prefix.is_empty() || base.starts_with(prefix) {
        base.to_string()
    } else {
        format!("{prefix}{base}")
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct GenerateKeyRequest {
    pub models: Vec<String>,
    pub max_budget: f64,
    /// Omitted for keys whose budget never resets (guest keys).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budget_duration: Option<String>,
    /// Key lifetime, e.g. `60d` for a guest window.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_alias: Option<String>,
}

/// Response from `/key/generate`; `/key/info` nests the same fields under `info`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct KeyInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_budget: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_duration: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spend: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub info: Option<Box<KeyInfo>>,
}

impl KeyInfo {
    /// The plaintext key, from either the top level or the nested `info` object.
    pub fn plaintext_key(&self) -> Option<&str> {
        self.key
            .as_deref()
            .or(self.token.as_deref())
            .or_else(|| self.info.as_ref().and_then(|i| i.plaintext_key()))
    }

    /// Budget, from either the top level or the nested `info` object.
    pub fn max_budget(&self) -> Option<f64> {
        self.max_budget
            .or_else(|| self.info.as_ref().and_then(|i| i.max_budget()))
    }

    /// Spend so far, from either the top level or the nested `info` object.
    pub fn spend(&self) -> Option<f64> {
        self.spend
            .or_else(|| self.info.as_ref().and_then(|i| i.spend()))
    }

    pub fn budget_duration(&self) -> Option<&str> {
        self.budget_duration
            .as_deref()
            .or_else(|| self.info.as_ref().and_then(|i| i.budget_duration()))
    }

    /// The key's allowed models, from either the top level or `info`.
    pub fn models(&self) -> Vec<String> {
        if !self.models.is_empty() {
            self.models.clone()
        } else {
            self.info
                .as_ref()
                .map(|info| info.models.clone())
                .unwrap_or_default()
        }
    }
}

/// One deployment from `GET /model/info`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ModelEntry {
    pub model_name: String,
    #[serde(default)]
    pub litellm_params: serde_json::Value,
    #[serde(default)]
    pub model_info: serde_json::Value,
}

impl ModelEntry {
    /// The deployment id, from `model_info.id` or a top-level `model_id`.
    pub fn id(&self) -> Option<String> {
        self.model_info
            .get("id")
            .and_then(|id| id.as_str())
            .map(str::to_string)
    }

    pub fn api_base(&self) -> Option<&str> {
        self.litellm_params
            .get("api_base")
            .and_then(|value| value.as_str())
    }
}

#[derive(Debug, Default, Deserialize)]
struct ModelListResponse {
    #[serde(default)]
    data: Vec<ModelEntry>,
}

#[derive(Clone)]
pub struct LitellmClient {
    http: reqwest::Client,
    base_url: String,
    master_key: String,
}

impl LitellmClient {
    pub fn new(base_url: impl Into<String>, master_key: impl Into<String>) -> Self {
        Self {
            http: reqwest::Client::new(),
            base_url: base_url.into().trim_end_matches('/').to_string(),
            master_key: master_key.into(),
        }
    }

    /// Create a LiteLLM key with a budget.
    pub async fn generate_key(
        &self,
        request: &GenerateKeyRequest,
    ) -> Result<KeyInfo, LitellmError> {
        let response = self
            .http
            .post(format!("{}/key/generate", self.base_url))
            .bearer_auth(&self.master_key)
            .json(request)
            .send()
            .await?;
        Self::parse(response).await
    }

    /// Look up a key's info by its plaintext value.
    pub async fn key_info(&self, key: &str) -> Result<KeyInfo, LitellmError> {
        let response = self
            .http
            .get(format!("{}/key/info", self.base_url))
            .bearer_auth(&self.master_key)
            .query(&[("key", key)])
            .send()
            .await?;
        Self::parse(response).await
    }

    /// Delete keys by alias (`POST /key/delete`). Missing keys are ignored by
    /// LiteLLM, so this is safe to call when a key may already be gone.
    pub async fn delete_key_alias(&self, alias: &str) -> Result<(), LitellmError> {
        let response = self
            .http
            .post(format!("{}/key/delete", self.base_url))
            .bearer_auth(&self.master_key)
            .json(&serde_json::json!({ "key_aliases": [alias] }))
            .send()
            .await?;
        Self::expect_success(response).await
    }

    /// Replace a key's allowed model list (`POST /key/update`).
    pub async fn update_key_models(
        &self,
        key: &str,
        models: &[String],
    ) -> Result<(), LitellmError> {
        let response = self
            .http
            .post(format!("{}/key/update", self.base_url))
            .bearer_auth(&self.master_key)
            .json(&serde_json::json!({ "key": key, "models": models }))
            .send()
            .await?;
        Self::expect_success(response).await
    }

    /// List the deployments the proxy knows about (`GET /model/info`).
    pub async fn list_models(&self) -> Result<Vec<ModelEntry>, LitellmError> {
        let response = self
            .http
            .get(format!("{}/model/info", self.base_url))
            .bearer_auth(&self.master_key)
            .send()
            .await?;
        let status = response.status();
        let body = response.text().await?;
        if !status.is_success() {
            return Err(LitellmError::Status {
                status: status.as_u16(),
                body,
            });
        }
        let parsed: ModelListResponse = serde_json::from_str(&body)?;
        Ok(parsed.data)
    }

    /// Create a deployment (`POST /model/new`), returning its model id.
    pub async fn add_model(&self, body: &serde_json::Value) -> Result<String, LitellmError> {
        let response = self
            .http
            .post(format!("{}/model/new", self.base_url))
            .bearer_auth(&self.master_key)
            .json(body)
            .send()
            .await?;
        let parsed: serde_json::Value = Self::parse_value(response).await?;
        Ok(parsed
            .get("model_info")
            .and_then(|info| info.get("id"))
            .and_then(|id| id.as_str())
            .or_else(|| parsed.get("model_id").and_then(|id| id.as_str()))
            .unwrap_or_default()
            .to_string())
    }

    /// Delete a deployment by its model id (`POST /model/delete`).
    pub async fn delete_model(&self, id: &str) -> Result<(), LitellmError> {
        let response = self
            .http
            .post(format!("{}/model/delete", self.base_url))
            .bearer_auth(&self.master_key)
            .json(&serde_json::json!({ "id": id }))
            .send()
            .await?;
        Self::expect_success(response).await
    }

    /// Create or replace the deployment named `model_name`, deleting any
    /// deployment with the same name first.
    pub async fn replace_model(
        &self,
        model_name: &str,
        litellm_params: serde_json::Value,
    ) -> Result<(), LitellmError> {
        for entry in self.list_models().await? {
            if entry.model_name == model_name {
                if let Some(id) = entry.id() {
                    self.delete_model(&id).await?;
                }
            }
        }
        self.add_model(&serde_json::json!({
            "model_name": model_name,
            "litellm_params": litellm_params,
            "model_info": { "towncompute": model_name },
        }))
        .await?;
        Ok(())
    }

    /// Delete every deployment named `model_name`, if any.
    pub async fn delete_model_by_name(&self, model_name: &str) -> Result<(), LitellmError> {
        for entry in self.list_models().await? {
            if entry.model_name == model_name {
                if let Some(id) = entry.id() {
                    self.delete_model(&id).await?;
                }
            }
        }
        Ok(())
    }

    async fn parse(response: reqwest::Response) -> Result<KeyInfo, LitellmError> {
        Ok(serde_json::from_str(&Self::body(response).await?)?)
    }

    async fn parse_value(response: reqwest::Response) -> Result<serde_json::Value, LitellmError> {
        let body = Self::body(response).await?;
        Ok(serde_json::from_str(&body).unwrap_or(serde_json::Value::Null))
    }

    async fn expect_success(response: reqwest::Response) -> Result<(), LitellmError> {
        Self::body(response).await.map(|_| ())
    }

    /// Read a response body, turning a non-2xx status into `LitellmError::Status`.
    async fn body(response: reqwest::Response) -> Result<String, LitellmError> {
        let status = response.status();
        let body = response.text().await?;
        if !status.is_success() {
            return Err(LitellmError::Status {
                status: status.as_u16(),
                body,
            });
        }
        Ok(body)
    }
}

// serde_json errors need a From impl for `?` above.
impl From<serde_json::Error> for LitellmError {
    fn from(error: serde_json::Error) -> Self {
        LitellmError::Status {
            status: 0,
            body: format!("invalid JSON: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_partial_json, header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn generate_key_sends_expected_request() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/key/generate"))
            .and(header("authorization", "Bearer master-secret"))
            .and(body_partial_json(serde_json::json!({
                "models": ["lucid-phi4-mini"],
                "max_budget": 5.0,
                "budget_duration": "30d",
                "metadata": {"account_id": "acct-1"}
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "key": "sk-generated",
                "key_alias": "tc-acct-1",
                "max_budget": 5.0,
                "budget_duration": "30d"
            })))
            .mount(&server)
            .await;

        let client = LitellmClient::new(server.uri(), "master-secret");
        let info = client
            .generate_key(&GenerateKeyRequest {
                models: vec!["lucid-phi4-mini".into()],
                max_budget: 5.0,
                budget_duration: Some("30d".into()),
                duration: None,
                metadata: Some(serde_json::json!({"account_id": "acct-1"})),
                key_alias: Some("tc-acct-1".into()),
            })
            .await
            .unwrap();

        assert_eq!(info.plaintext_key(), Some("sk-generated"));
        assert_eq!(info.max_budget(), Some(5.0));
    }

    #[tokio::test]
    async fn key_info_reads_nested_budget() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/key/info"))
            .and(header("authorization", "Bearer master-secret"))
            .and(query_param("key", "sk-lookup"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "key": "sk-lookup",
                "info": {
                    "key_alias": "tc-acct-1",
                    "max_budget": 5.0,
                    "budget_duration": "30d"
                }
            })))
            .mount(&server)
            .await;

        let client = LitellmClient::new(server.uri(), "master-secret");
        let info = client.key_info("sk-lookup").await.unwrap();
        assert_eq!(info.max_budget(), Some(5.0));
        assert_eq!(info.budget_duration(), Some("30d"));
    }

    #[tokio::test]
    async fn surfaces_http_errors() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/key/info"))
            .respond_with(ResponseTemplate::new(401).set_body_string("no auth"))
            .mount(&server)
            .await;

        let client = LitellmClient::new(server.uri(), "wrong");
        assert!(matches!(
            client.key_info("sk-x").await,
            Err(LitellmError::Status { status: 401, .. })
        ));
    }
}
