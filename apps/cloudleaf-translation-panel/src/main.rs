#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    use std::path::PathBuf;
    let mut args = std::env::args_os().skip(1).peekable();
    if args.peek().is_some_and(|arg| arg == "--tsf-broker") {
        std::process::exit(cloudleaf_translation_panel::native_translation_broker::run());
    }
    if args
        .next_if_eq(std::ffi::OsStr::new("--tsf-definition"))
        .is_some()
    {
        let Some(directory) = args
            .next()
            .map(PathBuf::from)
            .filter(|_| args.next().is_none())
        else {
            std::process::exit(2);
        };
        let result = cloudleaf_translation_panel::native_definition_broker::run(
            &directory,
            std::io::stdin().lock(),
            std::io::stdout().lock(),
        );
        std::process::exit(if result.is_ok() { 0 } else { 2 });
    }
    let mut directory = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|p| p.join("Cloudleaf/TranslationPanel"));
    let mut dictionary = None;
    while let Some(arg) = args.next() {
        if arg == "--settings-dir" {
            directory = args.next().map(PathBuf::from);
        } else if arg == "--dictionary" {
            dictionary = args.next().map(PathBuf::from);
        } else {
            cloudleaf_translation_panel::windows_ui::show_error(
                "参数：--settings-dir 目录 --dictionary catalog.json",
            );
            return;
        }
    }
    let Some(directory) = directory else {
        cloudleaf_translation_panel::windows_ui::show_error(
            "无法确定设置目录，请使用 --settings-dir 指定",
        );
        return;
    };
    if let Err(error) = cloudleaf_translation_panel::windows_ui::run(directory, dictionary) {
        cloudleaf_translation_panel::windows_ui::show_error(&error);
    }
}

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    use cloudleaf_translation_panel::{native_definition_broker, native_translation_broker};
    use std::path::PathBuf;
    let mut args = std::env::args_os().skip(1);
    match args
        .next()
        .and_then(|arg| arg.into_string().ok())
        .as_deref()
    {
        Some("--native-broker") if args.next().is_none() => {
            std::process::exit(native_translation_broker::run());
        }
        Some("--native-settings") if args.next().is_none() => {
            std::process::exit(cloudleaf_translation_panel::unix_settings::run());
        }
        Some(command @ ("--native-definition" | "--native-english-definition")) => {
            let Some(directory) = args
                .next()
                .map(PathBuf::from)
                .filter(|_| args.next().is_none())
            else {
                return std::process::ExitCode::from(2);
            };
            let input = std::io::stdin().lock();
            let output = std::io::stdout().lock();
            let result = if command == "--native-english-definition" {
                native_definition_broker::run_english(&directory, input, output)
            } else {
                native_definition_broker::run(&directory, input, output)
            };
            if result.is_ok() {
                std::process::ExitCode::SUCCESS
            } else {
                std::process::ExitCode::from(2)
            }
        }
        _ => std::process::ExitCode::from(2),
    }
}

#[cfg(not(any(windows, unix)))]
fn main() {
    eprintln!("当前平台不支持 Windows 翻译面板；跨平台翻译核心仍可独立使用");
    std::process::exit(2);
}
