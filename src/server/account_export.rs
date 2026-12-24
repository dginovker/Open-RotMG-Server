use super::*;
use axum::extract::{FromRequest, Request};
use std::{io::Write, time::Duration};

const DEADLINE: Duration = Duration::from_secs(15);
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Credentials {
    email: String,
    password: String,
}
#[derive(Debug)]
struct Failure(StatusCode, &'static str);
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.1)
    }
}
impl std::error::Error for Failure {}
impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let mut response = hiscores::json_error(self.0, self.1);
        if self.0 == StatusCode::TOO_MANY_REQUESTS {
            response
                .headers_mut()
                .insert("retry-after", "60".parse().unwrap());
        }
        response
            .headers_mut()
            .insert("cache-control", "no-store".parse().unwrap());
        response
    }
}
fn internal(stage: &'static str) -> Failure {
    // Store errors may contain persisted payloads; only the failed stage crosses this boundary.
    tracing::error!(stage, "account export failed");
    Failure(StatusCode::INTERNAL_SERVER_ERROR, stage)
}

pub(super) fn routes(a: &App) -> Router<App> {
    let post_only = |method: axum::routing::MethodRouter<App>| {
        method.fallback(|| async {
            Failure(
                StatusCode::METHOD_NOT_ALLOWED,
                "Use POST with email and password.",
            )
        })
    };
    Router::new()
        .route("/api/account/export", post_only(post(download)))
        .route("/api/account/death-fame", post_only(post(death_fame)))
        .layer(DefaultBodyLimit::max(2048))
        .layer(axum::middleware::from_fn_with_state(
            a.clone(),
            lifecycle::drain::http_entry,
        ))
        .layer(axum::middleware::from_fn(private_response))
}
async fn private_response(request: Request, next: axum::middleware::Next) -> Response {
    let mut response = next.run(request).await;
    if response.status().is_server_error() && !response.headers().contains_key("cache-control") {
        response = Failure(
            response.status(),
            "Account export admission/completion unavailable; retry shortly.",
        )
        .into_response();
    }
    response
        .headers_mut()
        .insert("cache-control", "no-store".parse().unwrap());
    response
}
#[derive(Clone, Copy)]
enum Report {
    Export,
    DeathFame,
}
async fn download(
    State(a): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
) -> Response {
    respond(a, peer, request, Report::Export).await
}
async fn death_fame(
    State(a): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
) -> Response {
    respond(a, peer, request, Report::DeathFame).await
}
async fn respond(a: App, peer: SocketAddr, request: Request, report: Report) -> Response {
    match tokio::time::timeout(DEADLINE, run(&a, peer, request, report)).await {
        Ok(Ok(response)) => response,
        Ok(Err(failure)) => failure.into_response(),
        Err(_) => Failure(
            StatusCode::GATEWAY_TIMEOUT,
            "Account export timed out; retry shortly.",
        )
        .into_response(),
    }
}
async fn run(
    a: &App,
    peer: SocketAddr,
    request: Request,
    report: Report,
) -> std::result::Result<Response, Failure> {
    if request.uri().query().is_some() {
        return Err(Failure(
            StatusCode::BAD_REQUEST,
            "Export accepts only a JSON email/password body, not query parameters.",
        ));
    }
    // Match ordinary account requests: absent Origin is allowed for nonbrowser clients.
    if request
        .headers()
        .get("origin")
        .is_some_and(|v| v.to_str().ok() != Some(a.origin.as_str()))
    {
        return Err(Failure(
            StatusCode::FORBIDDEN,
            "Account export origin denied.",
        ));
    }
    let ip = request_ip(a, request.headers(), peer).map_err(|_| {
        Failure(
            StatusCode::BAD_REQUEST,
            "Invalid account export request identity.",
        )
    })?;
    if !rate_allow(
        &mut a.requests.lock().expect("request registry poisoned"),
        ip,
        std::time::Instant::now(),
    ) {
        return Err(Failure(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many account requests; retry in one minute.",
        ));
    }
    let Json(credentials) = Json::<Credentials>::from_request(request, a)
        .await
        .map_err(|rejection| {
            Failure(
                rejection.status(),
                "Expected a bounded JSON object containing only email and password strings.",
            )
        })?;
    if credentials.password.is_empty() {
        return Err(Failure(
            StatusCode::UNAUTHORIZED,
            "Account credentials not valid.",
        ));
    }
    let authentication = a.authentication.clone().read_owned().await;
    let account = a
        .store
        .authenticate(credentials.email, credentials.password)
        .await
        .map_err(|error| {
            if error.is::<crate::store::InvalidCredentials>() {
                Failure(StatusCode::UNAUTHORIZED, "Account credentials not valid.")
            } else if error.is::<crate::store::AuthenticationBusy>() {
                Failure(
                    StatusCode::TOO_MANY_REQUESTS,
                    "Account authentication busy; retry shortly.",
                )
            } else {
                internal("Account export authentication unavailable; retry shortly.")
            }
        })?;
    let claim = a
        .try_claim(account)
        .map_err(|error| {
            if error.is::<lifecycle::AccountBusy>() {
                Failure(
                    StatusCode::CONFLICT,
                    "Leave the game and wait for your character to finish saving, then retry.",
                )
            } else {
                internal("Account export ownership unavailable; retry shortly.")
            }
        })?
        .ok_or(Failure(
            StatusCode::TOO_MANY_REQUESTS,
            "Account export capacity reached; retry shortly.",
        ))?;
    // The existing completion supervisor retains both guards if the HTTP waiter times out/disconnects.
    lifecycle::account(a, vec![account], "account_export", move |a| async move {
        let _authentication = authentication;
        let _claim = claim;
        if let Report::DeathFame = report {
            return death_fame_report(&a, account).await;
        }
        let saved = a.store.export_account_save(account).await.map_err(|error| {
            if error.is::<crate::store::world_events::UnsettledWorldEvents>() {
                Failure(
                    StatusCode::CONFLICT,
                    "Your account is still saving recent game activity. Wait a few seconds, then retry export while out of the game.",
                )
            } else {
                let stage = "Account export snapshot validation failed; contact support.";
                tracing::error!(account, stage, error = format!("{error:#}"), "account export failed");
                Failure(StatusCode::INTERNAL_SERVER_ERROR, stage)
            }
        })?;
        let mut body = Bounded(Vec::new());
        serde_json::to_writer(&mut body, &saved).map_err(|_| {
            internal("Account export serialization/32 MiB limit failed; contact support.")
        })?;
        Ok((
            [
                ("content-type", "application/json".to_string()),
                ("cache-control", "no-store".to_string()),
                (
                    "content-disposition",
                    format!(
                        "attachment; filename=\"openrotmg-account-{}.json\"",
                        saved.exported_at
                    ),
                ),
            ],
            body.0,
        )
            .into_response())
    })
    .await
    .map_err(|error| match error.downcast::<Failure>() {
        Ok(failure) => failure,
        Err(_) => internal("Account export completion failed; retry shortly."),
    })
}
async fn death_fame_report(a: &App, account: i32) -> anyhow::Result<Response> {
    let living = a.store.living_death_fame(account).await.map_err(|error| {
        let stage = "Death fame projection failed; contact support.";
        tracing::error!(
            account,
            stage,
            error = format!("{error:#}"),
            "death fame projection failed"
        );
        Failure(StatusCode::INTERNAL_SERVER_ERROR, stage)
    })?;
    tracing::info!(
        account,
        characters = living.len(),
        "living death fame projected"
    );
    let characters = living.iter().map(|l| {
        let c = &l.character;
        // Each admitted projectile adds one lifetime shot, so an attack adds NumProjectiles shots.
        let fire = (c.items[0] != -1).then(|| -> anyhow::Result<_> {
            let weapon = a.content.get(u16::try_from(c.items[0])?)?;
            let period = crate::world::attack_period(c.effective(&a.content)?[5], weapon.rate, false);
            Ok(serde_json::json!({"weapon": weapon.name, "shots_per_second": f64::from(weapon.shots) * 1000. / f64::from(period)}))
        }).transpose()?;
        anyhow::Ok(serde_json::json!({
            "id": c.id, "name": c.name, "class": c.class, "level": c.level, "lifetime": c.lifetime, "fire": fire,
            "death_fame": l.receipt.as_ref().map(|r| serde_json::json!({
                "base": r.base,
                "bonuses": r.rows.iter().map(|b| serde_json::json!({"name": b.kind.id(), "description": b.kind.description(), "fame": b.amount})).collect::<Vec<_>>(),
                "total": r.total,
            })),
        }))
    }).collect::<anyhow::Result<Vec<_>>>().map_err(|error| {
        let stage = "Death fame weapon cadence failed; contact support.";
        tracing::error!(account, stage, error = format!("{error:#}"), "death fame projection failed");
        Failure(StatusCode::INTERNAL_SERVER_ERROR, stage)
    })?;
    Ok((
        [("cache-control", "no-store")],
        Json(serde_json::json!({ "characters": characters })),
    )
        .into_response())
}
struct Bounded(Vec<u8>);
impl Write for Bounded {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() as u64 > crate::store::account_save::MAX_BYTES - self.0.len() as u64 {
            return Err(std::io::Error::other("account save exceeds 32 MiB"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
#[cfg(test)]
mod tests;
