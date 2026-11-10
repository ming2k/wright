use clap::{CommandFactory, FromArgMatches};
use std::io::Write;
use tracing::Instrument;
use tracing_subscriber::EnvFilter;
use wright::cli::Cli;
use wright::config::GlobalConfig;
use wright::error::Diagnostic;
use wright::util::logging::{ColorMode, set_color_mode, set_verbose, today_log_path};
use wright::util::progress;

fn main() {
    preconfigure_color();
    install_panic_hook();

    // Disable interactive git terminal prompts in CLI to prevent hanging on credentials for private repos.
    if std::env::var_os("GIT_TERMINAL_PROMPT").is_none() {
        // SAFETY: Called at the very beginning of main before Tokio creates any worker threads.
        unsafe {
            std::env::set_var("GIT_TERMINAL_PROMPT", "0");
        }
    }

    // Isolation setup must begin before Tokio creates worker threads. The
    // helper then owns every fork/unshare/mount operation in a fresh,
    // single-threaded process.
    if wright::isolation::is_helper_process() {
        wright::isolation::run_helper_process();
    }
    run_cli();
}

fn preconfigure_color() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut iter = args.iter();
    let mut selected = None;
    while let Some(arg) = iter.next() {
        if arg == "--" {
            break;
        }
        if let Some(value) = arg.strip_prefix("--color=") {
            selected = Some(value);
        } else if arg == "--color"
            && let Some(value) = iter.next()
        {
            selected = Some(value.as_str());
        }
    }
    if let Some(value) = selected {
        set_color_mode(match value {
            "always" => ColorMode::Always,
            "never" => ColorMode::Never,
            _ => ColorMode::Auto,
        });
    }
}

fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        progress::stop_from_panic();
        let lines = wright::util::diagnostic::format_panic_report(info.payload(), info.location());
        let mut stderr = std::io::stderr().lock();
        if wright::util::term::is_stderr_tty() {
            let _ = stderr.write_all(b"\r\x1b[K");
        }
        for line in lines {
            let _ = writeln!(stderr, "{line}");
        }
        let _ = stderr.flush();
    }));
}

#[tokio::main]
async fn run_cli() {
    let cli = match parse_cli() {
        Ok(cli) => cli,
        Err(error) => report_cli_error(error),
    };

    set_color_mode(match cli.color {
        wright::cli::common::ColorModeArg::Auto => ColorMode::Auto,
        wright::cli::common::ColorModeArg::Always => ColorMode::Always,
        wright::cli::common::ColorModeArg::Never => ColorMode::Never,
    });
    set_verbose(cli.verbose);

    // 1. Load Configuration First — pre-logging, so render a bootstrap
    //    diagnostic block instead of the tracing layer.
    let config = match GlobalConfig::load(cli.config.as_deref()) {
        Ok(config) => config,
        Err(error) => {
            let message = error.to_string();
            let mut lines = message.lines();
            let headline = lines.next().unwrap_or("unknown configuration error");
            let mut diagnostic = Diagnostic::new(format!("failed to load config: {headline}"))
                .notes(lines.map(str::to_string))
                .help("fix the configuration file and re-run");
            if let Some(path) = cli.config.as_deref() {
                diagnostic = diagnostic.location(path);
            }
            wright::util::diagnostic::report_bootstrap_error(&diagnostic);
            std::process::exit(1);
        }
    };

    // 2. Setup Logging (File + Console Handlers)
    let filter = if cli.verbose > 1 {
        EnvFilter::new("trace")
    } else if cli.verbose > 0 {
        EnvFilter::new("debug")
    } else if cli.quiet {
        EnvFilter::new("warn")
    } else {
        EnvFilter::new("info")
    };

    let logs_dir = config.general.logs_dir.clone();
    let _log_guard = wright::util::logging::init_logging(&logs_dir, filter);

    // Generate a trace ID for this command invocation and propagate it.
    let trace_id = wright::util::logging::init_trace_id();
    let span = tracing::info_span!("wright_command", trace_id = %trace_id);

    // 3. Dispatch Command. Instrument the future rather than holding an
    //    `Entered` guard across `.await`: the latter is thread-local and is
    //    lost when the async task migrates between worker threads.
    let result = wright::cli::dispatch(cli, &config)
        .instrument(span.clone())
        .await;

    if let Err(error) = result {
        // Keep the command span current for the final log events. There is no
        // further await after this point, so a thread-local guard is safe.
        let _span_guard = span.enter();

        // Cancellation is a signal boundary, not a fatal diagnostic: the
        // signal handler already printed the interrupt notice. Clean up and
        // use the conventional SIGINT exit status.
        if matches!(&error, wright::error::WrightError::Cancelled) {
            progress::stop();
            wright::util::logging::suppress_cli_output();
            tracing::warn!(event = "command.cancelled", "command cancelled");
            drop(_log_guard);
            std::process::exit(130);
        }

        // Suppress the one-line CLI error renderer before recording the
        // structured file-log event; the fatal boundary below owns the only
        // terminal representation.
        wright::util::logging::suppress_cli_output();
        tracing::error!(
            event = "command.failed",
            error = %wright::util::diagnostic::flatten_error_causes(&error),
            trace_id = %trace_id,
            "command failed"
        );

        let log_path = today_log_path(&logs_dir);
        wright::util::diagnostic::report_fatal_error(&error, &log_path);

        // Explicitly drop the tracing worker guard to flush all buffered log
        // entries before exiting the process.
        drop(_log_guard);

        std::process::exit(1);
    }

    // Success: remove any row left by a span that outlived its operation and
    // stop the ticker from redrawing before the process exits.
    progress::stop();
}

/// Parse the CLI with Clap's own help/version colouring aligned to the same
/// policy as the rest of Wright's terminal output. Clap would otherwise colour
/// help on a TTY even when the user passed `--color=never`.
fn parse_cli() -> Result<Cli, clap::Error> {
    let color = if wright::util::logging::color_enabled() {
        clap::ColorChoice::Always
    } else {
        clap::ColorChoice::Never
    };
    let command = Cli::command().color(color);
    let matches = command.try_get_matches()?;
    Cli::from_arg_matches(&matches)
}

fn report_cli_error(error: clap::Error) -> ! {
    use clap::error::ErrorKind;

    if matches!(
        error.kind(),
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
    ) {
        error.exit();
    }

    let rendered = wright::util::term::sanitize_terminal_text(&error.to_string());
    let mut diagnostic = Diagnostic::new("invalid command line");
    for line in rendered.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            continue;
        }
        let line = line.strip_prefix("error: ").unwrap_or(line);
        diagnostic = diagnostic.note(line);
    }
    diagnostic = diagnostic.help("run `wright --help` for the full command reference");
    wright::util::diagnostic::report_bootstrap_error(&diagnostic);
    std::process::exit(2);
}
