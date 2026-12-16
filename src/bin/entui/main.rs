use crate::app::App;
use clap::Parser;

pub mod app;
pub mod components;
pub mod discover;
pub mod event;
pub mod ui;

#[cfg(test)]
mod tests;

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

/// A terminal UI for the issues in one repository, or in every repository
/// under a directory.
#[derive(Debug, clap::Parser)]
#[command(version, about, long_about = None)]
struct Args {
    /// Show every repository with issues under the current directory, one tab
    /// each, instead of only the current directory's own repository.
    ///
    /// The scan runs before the screen is taken over, reporting what it is
    /// walking on stderr.  It has no depth limit and no ignore list, so the
    /// directory it is started in is exactly the tree that gets read - all of
    /// it, including a home directory, if that is where it was started.
    ///
    /// Without this, entui shows just the repository in the current directory
    /// and shows no tab bar; if the current directory is not a repository at
    /// all, it says so and points here.
    #[arg(long = "discover")]
    discover: bool,
}

/// `count` with the right form of a word that does not pluralize by adding an
/// `s`.  Zero takes the plural, which is the form a scan that found nothing
/// needs.
fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

#[tokio::main]
async fn main() -> color_eyre::Result<()> {
    simple_logging::log_to_file(log_path(), log::LevelFilter::Debug).unwrap();
    log::info!("entui starting up");
    color_eyre::install()?;
    let args = Args::parse();
    // Everything that has to be true before the terminal is taken over happens
    // here, so a user sees it instead of a blank screen: a scan that cannot say
    // what it was pointed at is a startup error.
    let discovery = if args.discover {
        let cwd = std::env::current_dir().map_err(discover::Error::NoCurrentDirectory)?;
        // The walk, and the line that says it is going: there is no screen to
        // draw a spinner on yet, and a tree the size of a home directory takes
        // long enough to want one.
        let mut progress = discover::Progress::stderr();
        let found = discover::scan(&cwd, &mut |dir, n| progress.visited(dir, n))?;
        progress.finish();
        // The one-line answer, printed while the terminal is still the user's:
        // however many directories it took, that is what the tabs are about to
        // come from - or what was searched, when the answer is none.
        eprintln!(
            "discovered {} in {}",
            plural(found.repos.len(), "repository", "repositories"),
            plural(found.scanned, "directory", "directories"),
        );
        Some(found.repos)
    } else {
        None
    };
    let app = match discovery {
        Some(repos) => App::new_discovered(repos),
        None => App::new()?,
    };
    let terminal = ratatui::init();
    let result = app.run(terminal).await;
    ratatui::restore();
    result
}
