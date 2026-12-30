#![windows_subsystem = "windows"]

mod app;
mod audio;
mod autostart;
mod cli;
mod config;
mod engine;
mod foreground;
mod hotkey;
mod inject;
mod live;
mod openlogi;
mod openlogi_apply;
mod overlay;
mod settings;
mod shortcut;
mod tray;
mod util;
mod vocab;

use std::process::ExitCode;

use cli::Command;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let command = cli::parse(&args);
    if !matches!(command, Ok(Command::Run { .. })) {
        cli::attach_console();
    }
    let result = match command {
        Err(e) => {
            cli::error(&format!("{e}\n\n{}", cli::HELP));
            return ExitCode::from(2);
        }
        Ok(Command::Run { open }) => {
            // SAFETY: antes de criar qualquer janela.
            unsafe {
                let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            }
            app::run(open)
                .map(|()| String::new())
                .map_err(|e| e.to_string())
        }
        Ok(Command::Control(c)) => app::send(c).map(|()| String::new()),
        Ok(Command::Transcribe(path)) => cli::transcribe(&path),
        Ok(Command::List) => cli::list(),
        Ok(Command::Link { target, device }) => cli::link(target, device),
        Ok(Command::Unlink(target)) => openlogi::do_unlink(target),
        Ok(Command::Help) => Ok(cli::HELP.to_string()),
    };
    match result {
        Ok(text) => {
            if !text.is_empty() {
                cli::print(&text);
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            cli::error(&e);
            ExitCode::FAILURE
        }
    }
}
