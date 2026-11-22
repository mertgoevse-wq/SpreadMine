//! Read-only diagnostic for MoneroOcean's public wallet API.
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let wallet = std::env::args()
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("Public XMR receive address required"))?;
    anyhow::ensure!(
        wallet.len() == 95 && wallet.bytes().all(|b| b.is_ascii_alphanumeric()),
        "Invalid public address format"
    );
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()?;
    let url = format!("https://api.moneroocean.stream/miner/{wallet}/stats");
    match client.get(url).send().await {
        Ok(response) => println!("{}", response.error_for_status()?.text().await?),
        Err(error) => {
            eprintln!("{error:?}");
            return Err(error.into());
        }
    }
    Ok(())
}
