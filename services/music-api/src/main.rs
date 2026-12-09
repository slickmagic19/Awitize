use std::sync::Arc;

#[tokio::main]
async fn main() {
    let cfg = music_api::Config::from_env();
    let bind = cfg.bind.clone();
    let app = match music_api::App::new(cfg) {
        Ok(a) => Arc::new(a),
        Err(e) => {
            eprintln!("music-api: {e}");
            std::process::exit(1);
        }
    };
    let listener = match tokio::net::TcpListener::bind(&bind).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("music-api: cannot bind {bind}: {e}");
            std::process::exit(1);
        }
    };
    println!("music-api listening on http://{bind}");
    if let Err(e) = axum::serve(listener, music_api::router(app)).await {
        eprintln!("music-api: {e}");
        std::process::exit(1);
    }
}
