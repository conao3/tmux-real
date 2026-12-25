mod app;
mod config;
mod gist;
mod state;
mod tmux;

use clap::{Args, Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(name = "tmux-real", version)]
#[command(about = "Post tmux pane viewports to secret GitHub gists on timeout.")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Set default options on the current tmux server.
    Init,
    /// Validate configuration locally without capturing or posting.
    Check,
    /// Show the scheduler, challenge and last post for the current tmux server.
    Status,
    /// Run a single challenge now.
    Once,
    /// Start the scheduler for the calling session.
    Start,
    /// Skip the active challenge and keep the scheduler running.
    Skip,
    /// Stop the scheduler and any active challenge.
    Stop,
    /// Post the calling session immediately.
    #[command(name = "post-now")]
    PostNow,
    #[command(hide = true, name = "__daemon")]
    Daemon(DaemonArgs),
}

#[derive(Debug, Args)]
struct DaemonArgs {
    #[arg(long)]
    socket_path: String,
    #[arg(long)]
    server_pid: u32,
    #[arg(long)]
    target_session: String,
}

fn main() {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Init => app::cmd_init(),
        Command::Check => app::cmd_check(),
        Command::Status => app::cmd_status(),
        Command::Once => app::cmd_once(),
        Command::Start => app::cmd_start(),
        Command::Skip => app::cmd_skip(),
        Command::Stop => app::cmd_stop(),
        Command::PostNow => app::cmd_post_now(),
        Command::Daemon(args) => {
            app::cmd_daemon(args.socket_path, args.server_pid, args.target_session)
        }
    };

    if let Err(err) = result {
        eprintln!("{err:#}");
        std::process::exit(1);
    }
}
