//! The address that agents connect to.

use scafra::{
    extension::Extension,
    prelude::*,
    web::axum::{
        body::Bytes,
        http::{header, HeaderMap, StatusCode},
        response::IntoResponse,
    },
};
use serde_json::json;

use crate::{
    protocol::{self, Server},
    McpSettings, Tools,
};

/// The address `/mcp`.
#[controller("/mcp")]
pub struct McpRoutes {
    tools: Tools,
    settings: Settings<McpSettings>,
    extension: Extension,
}

#[routes]
impl McpRoutes {
    /// Messages of the Model Context Protocol.
    #[post("/")]
    async fn receive(&self, headers: HeaderMap, body: Bytes) -> Response {
        if !self.settings.enabled {
            return Problem::new(404, "not_found").into_response();
        }
        if !self.trusts(&headers) {
            return Problem::new(403, "wrong_origin")
                .detail("this page may not call the tools")
                .into_response();
        }
        let server = Server {
            name: self.extension.application(),
            version: self.extension.version(),
        };
        let (status, body) =
            protocol::answer(server, &self.settings, &self.tools, &headers, &body).await;
        let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        match body {
            Some(body) => (status, Json(body)).into_response(),
            None => status.into_response(),
        }
    }
}

impl McpRoutes {
    /// A page of another site can reach an application on the computer of its
    /// visitor, and make the browser believe that it has the same origin. So
    /// only origins that somebody has chosen are let in. Programs send none.
    fn trusts(&self, headers: &HeaderMap) -> bool {
        let Some(origin) = headers.get(header::ORIGIN) else {
            return true;
        };
        let Ok(origin) = origin.to_str() else {
            return false;
        };
        let own = self
            .settings
            .address
            .as_deref()
            .is_some_and(|address| address.trim_end_matches('/').eq_ignore_ascii_case(origin));
        own || self.extension.config().is_ok_and(|config| {
            let allowed = &config.server.cors.allowed_origins;
            allowed
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(origin))
        })
    }
}

/// Says to agents where a user signs in. See RFC 9728.
#[controller("/.well-known/oauth-protected-resource", public)]
pub struct McpLogin {
    settings: Settings<McpSettings>,
}

#[routes]
impl McpLogin {
    #[get("/")]
    async fn whole(&self) -> Result<Response, Problem> {
        self.describe()
    }

    #[get("/mcp")]
    async fn of_mcp(&self) -> Result<Response, Problem> {
        self.describe()
    }
}

impl McpLogin {
    fn describe(&self) -> Result<Response, Problem> {
        if !self.settings.enabled {
            return Err(Problem::new(404, "not_found"));
        }
        let (Some(address), Some(server)) =
            (&self.settings.address, &self.settings.authorization_server)
        else {
            return Err(Problem::new(404, "not_found"));
        };
        let resource = format!("{}/mcp", address.trim_end_matches('/'));
        Ok(Json(json!({
            "resource": resource,
            "authorization_servers": [server],
            "bearer_methods_supported": ["header"],
        }))
        .into_response())
    }
}
