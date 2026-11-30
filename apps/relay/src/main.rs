//! `pao-relay [addr]` (default 0.0.0.0:8787). Put TLS in front (a reverse proxy);
//! content is end-to-end encrypted regardless.

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().init();
    let addr = std::env::args().nth(1).unwrap_or_else(|| "0.0.0.0:8787".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!("pao-relay on ws://{}", listener.local_addr()?);
    pao_relay::serve(listener, None).await?;
    Ok(())
}
