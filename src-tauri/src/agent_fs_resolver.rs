use std::future::Future;
use std::pin::Pin;

use serde_json::Value;

use crate::agent_fs_support::DispatchBody;

pub type AgentFsFuture<'a> = Pin<Box<dyn Future<Output = Result<DispatchBody, String>> + Send + 'a>>;

pub trait AgentFsResolver: Send + Sync {
    fn operation(&self) -> &'static str;

    fn resolve<'a>(
        &'a self,
        params: &'a Value,
        root: &'a str,
        prefix: &'a str,
    ) -> AgentFsFuture<'a>;
}

pub fn ready<'a>(result: Result<DispatchBody, String>) -> AgentFsFuture<'a> {
    Box::pin(async move { result })
}
