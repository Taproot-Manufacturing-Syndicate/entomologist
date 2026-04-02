use crate::app::App;

pub mod app;
pub mod components;
pub mod event;
pub mod ui;

#[tokio::main]
async fn main() -> color_eyre::Result<()> {
    simple_logging::log_to_file("/tmp/entui.log", log::LevelFilter::Debug).unwrap();
    log::info!("entui starting up");
    color_eyre::install()?;
    let app = App::new()?;
    let terminal = ratatui::init();
    let result = app.run(terminal).await;
    ratatui::restore();
    result
}
