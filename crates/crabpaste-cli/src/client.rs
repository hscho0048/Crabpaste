use anyhow::{Context, Result};
use crabpaste_core::config::load_or_create_state;
use serde::de::DeserializeOwned;
use serde::Serialize;

pub struct LocalAgentClient {
    base_url: String,
    client: reqwest::Client,
}

impl LocalAgentClient {
    pub fn from_override(override_url: Option<String>) -> Result<Self> {
        Ok(Self {
            base_url: local_base_url(override_url)?,
            client: reqwest::Client::new(),
        })
    }

    pub async fn get<T>(&self, path: &str) -> Result<T>
    where
        T: DeserializeOwned,
    {
        let response = self
            .client
            .get(self.url(path))
            .send()
            .await
            .context("failed to reach local crabpaste agent")?;

        decode_response(response).await
    }

    pub async fn post<Req, Res>(&self, path: &str, body: &Req) -> Result<Res>
    where
        Req: Serialize + ?Sized,
        Res: DeserializeOwned,
    {
        let response = self
            .client
            .post(self.url(path))
            .json(body)
            .send()
            .await
            .context("failed to reach local crabpaste agent")?;

        decode_response(response).await
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url.trim_end_matches('/'), path)
    }
}

fn local_base_url(override_url: Option<String>) -> Result<String> {
    if let Some(url) = override_url {
        if url.starts_with("http://") || url.starts_with("https://") {
            return Ok(url.trim_end_matches('/').to_string());
        }
        return Ok(format!("http://{}", url.trim_end_matches('/')));
    }

    let (_, state) = load_or_create_state()?;
    Ok(format!("http://127.0.0.1:{}", state.config.listen_port))
}

async fn decode_response<T>(response: reqwest::Response) -> Result<T>
where
    T: DeserializeOwned,
{
    if response.status().is_success() {
        return response
            .json::<T>()
            .await
            .context("failed to parse JSON response");
    }

    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    anyhow::bail!("agent returned {status}: {text}")
}
