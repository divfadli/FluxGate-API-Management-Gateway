//! Configuration distribution: bootstrap fetch, NATS subscription, atomic swap.
//!
//! Resilience: if NATS is unreachable the data plane keeps serving the last
//! in-memory snapshot and reconnects with capped backoff, reconciling by
//! re-fetching the bootstrap snapshot on every (re)connect.

use std::sync::Arc;
use std::time::Duration;

use fluxgate_shared::{subjects, GatewaySnapshot, IpBlockedEvent, KeyRevokedEvent};
use futures_util::StreamExt;
use tokio::sync::watch;

use crate::state::{AppState, CompiledConfig};

#[derive(Clone)]
pub struct ConfigSyncConfig {
    pub bootstrap_url: String,
    pub nats_url: String,
    pub pepper: String,
    pub interval: Duration,
}

pub struct ConfigSync {
    cfg: ConfigSyncConfig,
    state: Arc<AppState>,
}

impl ConfigSync {
    pub fn new(cfg: ConfigSyncConfig, state: Arc<AppState>) -> Self {
        Self { cfg, state }
    }

    /// Fetch the latest published snapshot from the control plane. Used at
    /// startup and after every reconnect to reconcile missed events.
    pub async fn bootstrap(&self) -> Result<i64, String> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|e| e.to_string())?;
        let resp = client
            .get(&self.cfg.bootstrap_url)
            .send()
            .await
            .map_err(|e| format!("bootstrap request failed: {e}"))?;
        if !resp.status().is_success() {
            // 404 simply means "no config published yet" — serve empty config.
            if resp.status() == reqwest::StatusCode::NOT_FOUND {
                tracing::info!("no published config yet; starting with empty routing table");
                return Ok(0);
            }
            return Err(format!("bootstrap returned HTTP {}", resp.status()));
        }
        let snapshot: GatewaySnapshot = resp
            .json()
            .await
            .map_err(|e| format!("invalid bootstrap payload: {e}"))?;
        self.apply(snapshot)
    }

    fn apply(&self, snapshot: GatewaySnapshot) -> Result<i64, String> {
        let version = snapshot.config_version;
        let compiled = CompiledConfig::compile(&snapshot)?;
        self.state.apply(compiled);
        tracing::info!(
            config_version = version,
            routes = snapshot.routes.len(),
            keys = snapshot.api_keys.len(),
            "configuration applied"
        );
        Ok(version)
    }

    /// Run the subscription loop forever, reconnecting with capped backoff.
    pub async fn run(self: Arc<Self>, shutdown: watch::Receiver<bool>) {
        let mut backoff = Duration::from_millis(500);
        loop {
            if *shutdown.borrow() {
                return;
            }
            // Reconcile before subscribing so events during the fetch window
            // are picked up by the live subscription afterwards.
            if let Err(e) = self.bootstrap().await {
                tracing::warn!(error = %e, "bootstrap reconciliation failed; serving last snapshot");
            }

            match self.subscribe_loop(shutdown.clone()).await {
                Ok(()) => return, // graceful shutdown
                Err(e) => {
                    self.state.metrics.nats_connected.set(0.0);
                    tracing::warn!(error = %e, retry_in_ms = backoff.as_millis(), "NATS subscription dropped");
                }
            }
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(15));
        }
    }

    async fn subscribe_loop(
        &self,
        mut shutdown: watch::Receiver<bool>,
    ) -> Result<(), String> {
        let client = async_nats::connect(&self.cfg.nats_url)
            .await
            .map_err(|e| format!("NATS connect failed: {e}"))?;
        let mut config_sub = client
            .subscribe(subjects::CONFIG_UPDATED)
            .await
            .map_err(|e| format!("NATS subscribe failed: {e}"))?;
        let mut revoke_sub = client
            .subscribe(subjects::KEY_REVOKED)
            .await
            .map_err(|e| format!("NATS subscribe failed: {e}"))?;
        let mut ip_sub = client
            .subscribe(subjects::IP_BLOCKED)
            .await
            .map_err(|e| format!("NATS subscribe failed: {e}"))?;

        self.state.metrics.nats_connected.set(1.0);
        tracing::info!(nats = %self.cfg.nats_url, "subscribed to configuration bus");

        loop {
            tokio::select! {
                _ = shutdown.changed() => {
                    if *shutdown.borrow() {
                        self.state.metrics.nats_connected.set(0.0);
                        return Ok(());
                    }
                }
                msg = config_sub.next() => {
                    match msg {
                        Some(msg) => self.on_config_message(msg.payload).await,
                        None => return Err("config subscription closed".into()),
                    }
                }
                msg = revoke_sub.next() => {
                    match msg {
                        Some(msg) => self.on_revoke_message(msg.payload),
                        None => return Err("revocation subscription closed".into()),
                    }
                }
                msg = ip_sub.next() => {
                    match msg {
                        Some(msg) => self.on_ip_message(msg.payload),
                        None => return Err("ip subscription closed".into()),
                    }
                }
            }
        }
    }

    async fn on_config_message(&self, payload: bytes::Bytes) {
        match serde_json::from_slice::<GatewaySnapshot>(&payload) {
            Ok(snapshot) => {
                if let Err(e) = self.apply(snapshot) {
                    self.state.metrics.config_reload_failures.inc();
                    tracing::error!(error = %e, "rejected invalid config; keeping previous snapshot");
                } else {
                    // Periodic gauge refresh for breaker state.
                    self.state.upstreams.apply_breaker_gauge(&self.state.metrics);
                }
            }
            Err(e) => {
                self.state.metrics.config_reload_failures.inc();
                tracing::error!(error = %e, "malformed config payload rejected");
            }
        }
    }

    fn on_revoke_message(&self, payload: bytes::Bytes) {
        match serde_json::from_slice::<KeyRevokedEvent>(&payload) {
            Ok(event) => {
                self.state.overlays.revoke_key(event.key_id);
                tracing::info!(key_id = %event.key_id, "API key revoked (fast-path)");
            }
            Err(e) => tracing::warn!(error = %e, "malformed key revocation event"),
        }
    }

    fn on_ip_message(&self, payload: bytes::Bytes) {
        match serde_json::from_slice::<IpBlockedEvent>(&payload) {
            Ok(event) => {
                self.state.overlays.block_ip(&event);
                tracing::info!(tenant = %event.tenant_id, ip = %event.ip, "IP blocked (fast-path)");
            }
            Err(e) => tracing::warn!(error = %e, "malformed ip block event"),
        }
    }
}

/// Periodically refresh breaker gauges independent of config publishes.
pub async fn run_gauge_refresher(state: Arc<AppState>, mut shutdown: watch::Receiver<bool>) {
    let mut ticker = tokio::time::interval(Duration::from_secs(2));
    loop {
        tokio::select! {
            _ = shutdown.changed() => {
                if *shutdown.borrow() { return; }
            }
            _ = ticker.tick() => {
                state.upstreams.apply_breaker_gauge(&state.metrics);
            }
        }
    }
}
