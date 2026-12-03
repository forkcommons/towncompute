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

#[derive(Debug, Clone, Serialize)]
pub struct GenerateKeyRequest {
    pub models: Vec<String>,
    pub max_budget: f64,
    pub budget_duration: String,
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

    async fn parse(response: reqwest::Response) -> Result<KeyInfo, LitellmError> {
        let status = response.status();
        let body = response.text().await?;
        if !status.is_success() {
            return Err(LitellmError::Status {
                status: status.as_u16(),
                body,
            });
        }
        Ok(serde_json::from_str(&body)?)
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
                budget_duration: "30d".into(),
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
