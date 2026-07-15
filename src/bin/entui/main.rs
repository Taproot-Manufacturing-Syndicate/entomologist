use crate::app::App;

pub mod app;
pub mod components;
pub mod event;
pub mod ui;

fn log_path() -> String {
    let filename = "entui.log";
    if let Some(cache) = dirs::cache_dir() {
        let dir = cache.join("entomologist");
        let _ = std::fs::create_dir_all(&dir);
        dir.join(filename)
            .into_os_string()
            .into_string()
            .unwrap_or_else(|_| "/tmp/entui.log".into())
    } else {
        "/tmp/entui.log".to_string()
    }
}

#[tokio::main]
async fn main() -> color_eyre::Result<()> {
    simple_logging::log_to_file(log_path(), log::LevelFilter::Debug).unwrap();
    log::info!("entui starting up");
    color_eyre::install()?;
    let app = App::new()?;
    let terminal = ratatui::init();
    let result = app.run(terminal).await;
    ratatui::restore();
    result
}
