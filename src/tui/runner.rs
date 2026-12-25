use anyhow::Result;

use crate::adapters;
use crate::config::AppConfig;
use crate::db::store::Store;
use crate::tui::search_worker::SearchWorker;
use crate::tui::sync_worker::{SyncRequest, SyncWorker};
use crate::tui::usage_worker::UsageWorker;
use crate::usage::UsageStart;

pub(crate) fn run(usage_start: Option<UsageStart>) -> Result<()> {
    run_with_status(usage_start, None)
}

pub(crate) fn run_with_status(
    usage_start: Option<UsageStart>,
    initial_status: Option<String>,
) -> Result<()> {
    use std::io;
    use std::time::Duration;

    use crossterm::execute;
    use crossterm::terminal::{
        Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode,
        enable_raw_mode,
    };
    use ratatui::Terminal;
    use ratatui::backend::CrosstermBackend;

    use crate::tui::app::App;
    use crate::tui::event::{AppEvent, poll_event};
    use crate::tui::icon_graphics::{IconRenderer, detect_graphics_protocol};
    use crate::tui::source_brand::{IconMode, IconStyle};
    use crate::tui::ui;

    fn restore_terminal() {
        drop(disable_raw_mode());
        drop(execute!(
            io::stdout(),
            crossterm::event::DisableMouseCapture,
            LeaveAlternateScreen,
            crossterm::cursor::Show
        ));
    }

    struct TerminalGuard;
    impl Drop for TerminalGuard {
        fn drop(&mut self) {
            restore_terminal();
        }
    }

    let usage_mode = usage_start.is_some();
    let known_sources = adapters::source_labels();
    let sources = if usage_start.is_some() {
        adapters::dashboard_source_labels()
    } else {
        known_sources.clone()
    };
    let mut config = AppConfig::load()?;
    config.normalize_sources(&known_sources);
    let store = Store::open_at(&Store::default_db_path()?)?;

    let previous_panic_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if cfg!(panic = "abort") {
            restore_terminal();
        }
        previous_panic_hook(info);
    }));
    enable_raw_mode()?;
    let guard = TerminalGuard;
    let icon_style = IconStyle::from_env();
    let graphics_protocol = detect_graphics_protocol(icon_style);
    let icon_mode = IconMode::resolve(icon_style, graphics_protocol);
    let mut icon_renderer = IconRenderer::new(graphics_protocol);
    let mut icon_slots = Vec::new();
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        crossterm::event::EnableMouseCapture,
        Clear(ClearType::All)
    )?;
    #[cfg(windows)]
    let mut query = if graphics_protocol == crate::tui::source_brand::GraphicsProtocol::QuerySixel {
        use std::io::Write;
        stdout.write_all(b"\x1b[16t\x1b[c")?;
        stdout.flush()?;
        Some((std::time::Instant::now(), crate::tui::event::DeviceAttributes::default()))
    } else {
        None
    };
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = match usage_start {
        Some(start) => App::new_for_usage(sources, config, start),
        None => App::new(&store, sources, config),
    };
    app.icon_mode = icon_mode;
    if cfg!(debug_assertions) {
        app.status_message = Some(
            "Debug builds skip automatic startup sync; press Ctrl+S or run cargo run -- sync"
                .into(),
        );
    }
    if let Some(status) = initial_status {
        app.status_message = Some(status);
    }
    let search_worker = SearchWorker::spawn();
    let sync_worker = SyncWorker::spawn();
    let usage_worker = UsageWorker::spawn();
    if !cfg!(debug_assertions) {
        let initial_sync = if usage_mode {
            SyncRequest::Dashboard
        } else {
            SyncRequest::Full { sources: None, scope: crate::project_scope::ProjectScope::Global }
        };
        app.sync_in_flight = sync_worker.refresh(initial_sync);
        if !app.sync_in_flight {
            app.fail_sync("Sync worker unavailable");
        }
    }
    if let Some(request) = app.take_usage_request(&store)
        && !usage_worker.refresh(request)
    {
        app.usage.fail_refresh("Usage worker unavailable");
    }
    let mut was_waiting_for_content = false;

    loop {
        app.poll_share_publish();
        app.poll_export();
        app.poll_retraction();
        app.poll_preview();
        app.poll_viewing(&store);
        app.viewing.poll_usage();
        while let Some(response) = search_worker.try_recv() {
            app.apply_search_response(&store, response);
        }
        while let Some(response) = sync_worker.try_recv() {
            app.apply_sync_response(&store, response);
        }
        while let Some(response) = usage_worker.try_recv() {
            app.apply_usage_response(response);
        }
        icon_slots.clear();
        terminal.draw(|f| {
            ui::render_with_icons(f, &app, &mut icon_slots);
            icon_renderer.prepare_buffer(f.buffer_mut(), &mut icon_slots);
        })?;
        if icon_renderer.upload_kitty_icons(terminal.backend_mut(), &icon_slots).is_err()
            || icon_renderer.flush_sixel_icons(terminal.backend_mut(), &icon_slots).is_err()
        {
            icon_renderer.cleanup(terminal.backend_mut());
            icon_renderer = IconRenderer::new(crate::tui::source_brand::GraphicsProtocol::None);
            app.icon_mode = IconMode::Fallback;
            terminal.resize(terminal.size()?.into())?;
            continue;
        }

        let size = terminal.size()?;
        app.set_terminal_size(size.width, size.height);
        let waiting_for_content =
            app.viewing.loading || (!app.search_pending && app.search_feedback.is_some());
        let tick_ms = if waiting_for_content && !was_waiting_for_content { 12 } else { 50 };
        was_waiting_for_content = waiting_for_content;
        let event = poll_event(Duration::from_millis(tick_ms))?;
        #[cfg(windows)]
        if let Some((start, probe)) = query.as_mut() {
            use crate::tui::event::ProbeEvent;
            let idle = matches!(event, AppEvent::Tick);
            if idle && crossterm::event::poll(Duration::ZERO)? {
                continue;
            }
            match probe.parse(&event, |key| app.handle_key(key, &store)) {
                ProbeEvent::Pending => continue,
                ProbeEvent::Reply { sixel, cell_size } => {
                    if sixel {
                        let protocol = crate::tui::source_brand::GraphicsProtocol::Sixel;
                        icon_renderer = IconRenderer::new_with_cell_size(protocol, cell_size);
                        app.icon_mode = IconMode::Graphics(protocol);
                    }
                    query = None;
                    continue;
                }
                ProbeEvent::Input if idle && start.elapsed() > Duration::from_secs(1) => {
                    query = None;
                }
                ProbeEvent::Input => {}
            }
        }
        match event {
            AppEvent::Key(key) => app.handle_key(key, &store),
            AppEvent::MouseDown { column, row } => app.handle_mouse_down(column, row, &store),
            AppEvent::MouseDrag { column, row } => app.handle_mouse_drag(column, row, &store),
            AppEvent::MouseUp => app.handle_mouse_up(),
            AppEvent::ScrollUp { column, row } => app.handle_mouse_scroll_up(column, row, &store),
            AppEvent::ScrollDown { column, row } => {
                app.handle_mouse_scroll_down(column, row, &store);
            }
            AppEvent::Tick => {}
        }

        if app.should_quit {
            break;
        }

        if let Some(request) = app.take_sync_request()
            && !sync_worker.refresh(request)
        {
            app.fail_sync("Sync worker unavailable");
        }
        if let Some(request) = app.take_usage_request(&store)
            && !usage_worker.refresh(request)
        {
            app.usage.fail_refresh("Usage worker unavailable");
        }
        app.try_search(&search_worker);
        while let Some(response) = search_worker.try_recv() {
            app.apply_search_response(&store, response);
        }
        while let Some(response) = sync_worker.try_recv() {
            app.apply_sync_response(&store, response);
        }
        while let Some(response) = usage_worker.try_recv() {
            app.apply_usage_response(response);
        }
        if app.should_quit {
            break;
        }
    }

    icon_renderer.cleanup(terminal.backend_mut());
    drop(guard);
    terminal.show_cursor()?;

    let exec_on_exit = app.exec_on_exit.take();
    drop(app);
    if let Some((command, cwd)) = exec_on_exit {
        exec_resume(&command, cwd.as_deref())?;
    }

    Ok(())
}

#[cfg(unix)]
fn exec_resume(command: &adapters::ResumeCommand, cwd: Option<&str>) -> Result<()> {
    use std::os::unix::process::CommandExt;

    let mut cmd = std::process::Command::new(&command.program);
    cmd.args(&command.args);
    if let Some(dir) = cwd
        && std::path::Path::new(dir).is_dir()
    {
        cmd.current_dir(dir);
    }
    let err = cmd.exec();
    Err(anyhow::anyhow!("failed to exec {}: {err}", command.program))
}

#[cfg(not(unix))]
fn exec_resume(command: &adapters::ResumeCommand, cwd: Option<&str>) -> Result<()> {
    let mut cmd = std::process::Command::new(&command.program);
    cmd.args(&command.args);
    if let Some(dir) = cwd
        && std::path::Path::new(dir).is_dir()
    {
        cmd.current_dir(dir);
    }
    let status =
        cmd.status().map_err(|e| anyhow::anyhow!("failed to run {}: {e}", command.program))?;
    std::process::exit(status.code().unwrap_or(0));
}
