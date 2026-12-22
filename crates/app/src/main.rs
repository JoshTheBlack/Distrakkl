mod crypto;
mod facts;
mod ids;
mod import;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("import") {
        let var = |n: &str| std::env::var(n).unwrap_or_default();
        let (key, previous) = (var("ENCRYPTION_KEY"), var("ENCRYPTION_KEY_PREVIOUS"));
        let run = async {
            let keys = import::OldKeys::new([key.as_str()].into_iter().chain(previous.split(',')))?;
            let db = distrakkl_store::Db::connect(&args[3]).await.map_err(|e| e.to_string())?;
            db.create_schema().await.map_err(|e| e.to_string())?;
            import::run(args[2].clone().into(), &db, crypto::Vault::new(&key), keys).await
        };
        match run.await {
            Ok(r) => println!("{}", serde_json::to_string_pretty(&r).unwrap_or_default()),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1)
            }
        }
    }
}
