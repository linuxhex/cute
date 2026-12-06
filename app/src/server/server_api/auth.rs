use anyhow::{bail, Result};
use async_trait::async_trait;

use super::ServerApi;
use panel_core::errors::AnyhowErrorExt as _;

// 注释掉 OAuth2 客户端类型定义 - 本地版本不需要 OAuth 认证
// /// OAuth2 client type alias for device authentication flow.
// /// This type has auth_url, device_auth_url, and token_url endpoints set.
// pub type OAuth2Client = oauth2::basic::BasicClient<
//     oauth2::EndpointSet,       // HasAuthUrl
//     oauth2::EndpointSet,       // HasDeviceAuthUrl
//     oauth2::EndpointNotSet,    // HasIntrospectionUrl
//     oauth2::EndpointNotSet,    // HasRevocationUrl
//     oauth2::EndpointSet,       // HasTokenUrl
// >;
use crate::auth::credentials::{AuthToken, Credentials};

#[derive(Clone, Debug, serde::Deserialize)]
#[allow(dead_code)]
pub struct AgentIdentity {
    pub uid: String,
    pub name: String,
    pub available: bool,
}

pub const AMBIENT_WORKLOAD_TOKEN_HEADER: &str = "X-Panel-Ambient-Workload-Token";
pub const CLOUD_AGENT_ID_HEADER: &str = "X-Panel-Cloud-Agent-ID";
const AMBIENT_WORKLOAD_TOKEN_DURATION: instant::Duration =
    instant::Duration::from_secs(3 * 60 * 60);

#[cfg_attr(test, mockall::automock)]
#[cfg_attr(not(target_family = "wasm"), async_trait)]
#[cfg_attr(target_family = "wasm", async_trait(?Send))]
pub trait AuthClient: 'static + Send + Sync {
    async fn get_or_refresh_access_token(&self) -> Result<AuthToken>;
    #[allow(dead_code)]
    async fn list_api_keys(&self)
        -> Result<Vec<panel_graphql::queries::api_keys::ApiKeyProperties>>;
    #[allow(dead_code)]
    async fn list_agent_identities(&self) -> Result<Vec<AgentIdentity>>;
    async fn get_or_create_ambient_workload_token(&self) -> Result<Option<String>>;
}

impl ServerApi {
    /// 从 AuthState 凭证取访问 token。无凭证 → "missing authentication
    /// credentials"（server_api 测试钉死的错误契约）。
    pub(super) async fn access_token(&self) -> Result<AuthToken> {
        let Some(credentials) = self.auth_state.credentials() else {
            bail!("missing authentication credentials");
        };

        match credentials {
            Credentials::ApiKey { key, .. } => Ok(AuthToken::ApiKey(key)),
            Credentials::Bearer(token) => Ok(AuthToken::Bearer(token)),
            // 测试凭证放行为 NoAuth（server_api 单测用 Test 凭证走通请求链路）；
            // SessionCookie 本地版无会话登录链路，视为缺凭证
            Credentials::Test => Ok(AuthToken::NoAuth),
            Credentials::SessionCookie => bail!("missing authentication credentials"),
        }
    }
}

#[cfg_attr(not(target_family = "wasm"), async_trait)]
#[cfg_attr(target_family = "wasm", async_trait(?Send))]
impl AuthClient for ServerApi {
    async fn get_or_refresh_access_token(&self) -> Result<AuthToken> {
        self.access_token().await
    }

    async fn list_api_keys(
        &self,
    ) -> Result<Vec<panel_graphql::queries::api_keys::ApiKeyProperties>> {
        Ok(vec![])
    }

    async fn list_agent_identities(&self) -> Result<Vec<AgentIdentity>> {
        Ok(vec![])
    }

    async fn get_or_create_ambient_workload_token(&self) -> Result<Option<String>> {
        if cfg!(target_family = "wasm") {
            return Ok(None);
        }

        {
            let cached = self.ambient_workload_token.lock();
            if let Some(ref token) = *cached {
                let is_valid = token.expires_at.is_none_or(|expires_at| {
                    chrono::Utc::now() + chrono::Duration::minutes(5) < expires_at
                });
                if is_valid {
                    return Ok(Some(token.token.clone()));
                }
            }
        }

        let workload_token = match panel_isolation_platform::issue_workload_token(Some(
            AMBIENT_WORKLOAD_TOKEN_DURATION,
        ))
        .await
        {
            Ok(token) => token,
            Err(panel_isolation_platform::IsolationPlatformError::NoIsolationPlatformDetected) => {
                return Ok(None);
            }
            Err(e) => return Err(e.into()),
        };

        let token_str = workload_token.token.clone();

        {
            let mut cached = self.ambient_workload_token.lock();
            *cached = Some(workload_token);
        }

        Ok(Some(token_str))
    }
}

#[derive(thiserror::Error, Debug)]
pub enum UserAuthenticationError {
    #[error("unexpected error occurred when fetching an ID token: {0:#}")]
    Unexpected(#[from] anyhow::Error),
}

impl panel_core::errors::ErrorExt for UserAuthenticationError {
    fn is_actionable(&self) -> bool {
        match self {
            UserAuthenticationError::Unexpected(err) => err.is_actionable(),
        }
    }
}

super::register_error!(UserAuthenticationError);
