#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use module_api::{
    Capability, CommandError, CommandErrorCode, CommandOutput, CommandRegistry, CommandResult,
    InitPhase, ModuleKind, ModuleMetadata, ModuleRegistration, ModuleResult, RegistryError,
    ShellCommand, installed_modules, runtime_info,
};
use spin::Mutex;

pub const SHELL_READY_MARKER: &str = "CUSTOM-OS SHELL READY";
pub const DEFAULT_PROMPT: &str = "custom-os> ";
pub const DEFAULT_COMMAND: &str = "help";
pub const MAX_PROMPT_BYTES: usize = 64;
pub const MAX_LINE_BYTES: usize = 512;
pub const MAX_TOKEN_BYTES: usize = 256;
pub const MAX_TOKENS: usize = 32;
pub const MAX_SCRIPT_LINES: usize = 64;
pub const DEFAULT_SMOKE_SCRIPT: &str = "version\nmodules\n";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TokenizeError {
    LineTooLong,
    TokenTooLong,
    TooManyTokens,
    UnterminatedQuote,
    DanglingEscape,
}

/// Splits a bounded command line with single quotes, double quotes, and escapes.
///
/// # Errors
///
/// Returns [`TokenizeError`] for malformed quoting or exceeded input bounds.
pub fn tokenize(line: &str) -> Result<Vec<String>, TokenizeError> {
    if line.len() > MAX_LINE_BYTES {
        return Err(TokenizeError::LineTooLong);
    }
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut escaped = false;
    let mut started = false;

    for character in line.chars() {
        if escaped {
            current.push(character);
            escaped = false;
            started = true;
        } else if character == '\\' {
            escaped = true;
            started = true;
        } else if let Some(delimiter) = quote {
            if character == delimiter {
                quote = None;
            } else {
                current.push(character);
            }
        } else if matches!(character, '\'' | '"') {
            quote = Some(character);
            started = true;
        } else if character.is_whitespace() {
            if started {
                push_token(&mut tokens, &mut current)?;
                started = false;
            }
        } else {
            current.push(character);
            started = true;
        }

        if current.len() > MAX_TOKEN_BYTES {
            return Err(TokenizeError::TokenTooLong);
        }
    }

    if escaped {
        return Err(TokenizeError::DanglingEscape);
    }
    if quote.is_some() {
        return Err(TokenizeError::UnterminatedQuote);
    }
    if started {
        push_token(&mut tokens, &mut current)?;
    }
    Ok(tokens)
}

fn push_token(tokens: &mut Vec<String>, current: &mut String) -> Result<(), TokenizeError> {
    if tokens.len() >= MAX_TOKENS {
        return Err(TokenizeError::TooManyTokens);
    }
    tokens.push(core::mem::take(current));
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EditorError {
    LineTooLong,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EditAction {
    Accepted(char),
    Backspace,
    Ignored,
    Submit(String),
}

#[derive(Debug, Default)]
pub struct LineEditor {
    line: String,
}

impl LineEditor {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            line: String::new(),
        }
    }

    #[must_use]
    pub fn line(&self) -> &str {
        &self.line
    }

    /// Applies one ASCII input byte to the bounded editor.
    ///
    /// # Errors
    ///
    /// Returns [`EditorError::LineTooLong`] when another printable byte would
    /// exceed [`MAX_LINE_BYTES`].
    pub fn accept_byte(&mut self, byte: u8) -> Result<EditAction, EditorError> {
        match byte {
            b'\n' | b'\r' => Ok(EditAction::Submit(core::mem::take(&mut self.line))),
            8 | 127 => {
                if self.line.pop().is_some() {
                    Ok(EditAction::Backspace)
                } else {
                    Ok(EditAction::Ignored)
                }
            }
            b' '..=b'~' => {
                if self.line.len() >= MAX_LINE_BYTES {
                    return Err(EditorError::LineTooLong);
                }
                let character = char::from(byte);
                self.line.push(character);
                Ok(EditAction::Accepted(character))
            }
            _ => Ok(EditAction::Ignored),
        }
    }
}

static COMMAND_REGISTRY: Mutex<CommandRegistry> = Mutex::new(CommandRegistry::new());
static LINE_EDITOR: Mutex<LineEditor> = Mutex::new(LineEditor::new());
static PROMPT: Mutex<&'static str> = Mutex::new(DEFAULT_PROMPT);
static CONFIGURED_DEFAULT_COMMAND: Mutex<&'static str> = Mutex::new(DEFAULT_COMMAND);
static SHUTDOWN_HOOK: Mutex<Option<fn()>> = Mutex::new(None);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShellInstallError {
    DuplicateCommand(&'static str),
    InvalidPrompt,
    InvalidDefaultCommand,
    ShutdownHookAlreadyInstalled,
}

impl From<RegistryError> for ShellInstallError {
    fn from(error: RegistryError) -> Self {
        match error {
            RegistryError::DuplicateCommand(name) => Self::DuplicateCommand(name),
        }
    }
}

/// Replaces the registry transactionally with commands from the generated
/// module order. `CommandRegistry` sorts by command name, so dispatch and help
/// output do not depend on link or initialization order.
///
/// # Errors
///
/// Returns [`ShellInstallError::DuplicateCommand`] on any name collision.
pub fn install_commands(
    registrations: &'static [&'static ModuleRegistration],
) -> Result<(), ShellInstallError> {
    let mut next = CommandRegistry::new();
    next.register_modules(registrations)?;
    *COMMAND_REGISTRY.lock() = next;
    Ok(())
}

/// Adds a static command slice to the active registry.
///
/// # Errors
///
/// Returns [`ShellInstallError::DuplicateCommand`] on a name collision.
pub fn register_commands(commands: &'static [ShellCommand]) -> Result<(), ShellInstallError> {
    COMMAND_REGISTRY.lock().register(commands)?;
    Ok(())
}

/// Replaces the interactive prompt with a bounded static string.
///
/// # Errors
///
/// Returns [`ShellInstallError::InvalidPrompt`] for an empty, multiline, or
/// overlong prompt.
pub fn install_prompt(prompt: &'static str) -> Result<(), ShellInstallError> {
    if prompt.is_empty() || prompt.len() > MAX_PROMPT_BYTES || prompt.contains(['\n', '\r']) {
        return Err(ShellInstallError::InvalidPrompt);
    }
    *PROMPT.lock() = prompt;
    Ok(())
}

/// Selects the command dispatched when the user submits an empty line.
///
/// # Errors
///
/// Returns [`ShellInstallError::InvalidDefaultCommand`] for an empty,
/// multiline, or overlong command.
pub fn install_default_command(command: &'static str) -> Result<(), ShellInstallError> {
    if command.trim().is_empty() || command.len() > MAX_LINE_BYTES || command.contains(['\n', '\r'])
    {
        return Err(ShellInstallError::InvalidDefaultCommand);
    }
    *CONFIGURED_DEFAULT_COMMAND.lock() = command;
    Ok(())
}

/// Installs the platform shutdown callback exactly once.
///
/// # Errors
///
/// Returns [`ShellInstallError::ShutdownHookAlreadyInstalled`] after the first
/// successful install.
pub fn install_shutdown_hook(hook: fn()) -> Result<(), ShellInstallError> {
    let mut current = SHUTDOWN_HOOK.lock();
    if current.is_some() {
        return Err(ShellInstallError::ShutdownHookAlreadyInstalled);
    }
    *current = Some(hook);
    Ok(())
}

#[must_use]
pub fn command_names() -> Vec<&'static str> {
    COMMAND_REGISTRY
        .lock()
        .commands()
        .iter()
        .map(|command| command.name)
        .collect()
}

/// Tokenizes and dispatches one command line.
///
/// # Errors
///
/// Returns a command error for invalid input, an unknown command, or a handler
/// failure.
pub fn execute_line(line: &str, output: &mut dyn CommandOutput) -> CommandResult {
    let tokens = tokenize(line).map_err(|error| match error {
        TokenizeError::LineTooLong | TokenizeError::TokenTooLong | TokenizeError::TooManyTokens => {
            CommandError::new(
                CommandErrorCode::ResourceExhausted,
                "shell input exceeds a bound",
            )
        }
        TokenizeError::UnterminatedQuote | TokenizeError::DanglingEscape => {
            CommandError::new(CommandErrorCode::InvalidInput, "invalid shell quoting")
        }
    })?;
    let Some(command_name) = tokens.first() else {
        return Ok(());
    };
    let command = COMMAND_REGISTRY.lock().find(command_name).ok_or_else(|| {
        CommandError::new(CommandErrorCode::UnknownCommand, "unknown shell command")
    })?;
    let arguments: Vec<_> = tokens[1..].iter().map(String::as_str).collect();
    (command.handler)(&arguments, output)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FeedEvent {
    Accepted,
    Backspace,
    Ignored,
    Submitted(CommandResult),
    Rejected(EditorError),
}

pub fn feed_byte(byte: u8, output: &mut dyn CommandOutput) -> FeedEvent {
    let action = LINE_EDITOR.lock().accept_byte(byte);
    match action {
        Ok(EditAction::Accepted(character)) => {
            let mut encoded = [0_u8; 4];
            output.write_str(character.encode_utf8(&mut encoded));
            FeedEvent::Accepted
        }
        Ok(EditAction::Backspace) => {
            output.write_str("\x08 \x08");
            FeedEvent::Backspace
        }
        Ok(EditAction::Ignored) => FeedEvent::Ignored,
        Ok(EditAction::Submit(line)) => {
            output.write_str("\n");
            let result = if line.trim().is_empty() {
                let default_command = *CONFIGURED_DEFAULT_COMMAND.lock();
                execute_line(default_command, output)
            } else {
                execute_line(&line, output)
            };
            if let Err(error) = result {
                output.write_line(&format!("error: {}", error.message));
            }
            write_prompt(output);
            FeedEvent::Submitted(result)
        }
        Err(error) => {
            output.write_str("\x07");
            FeedEvent::Rejected(error)
        }
    }
}

pub fn write_prompt(output: &mut dyn CommandOutput) {
    output.write_str(*PROMPT.lock());
}

pub fn write_ready(output: &mut dyn CommandOutput) {
    output.write_line(SHELL_READY_MARKER);
    write_prompt(output);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScriptReport {
    pub commands_executed: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScriptError {
    TooManyLines,
    CommandFailed { line: usize, source: CommandError },
}

/// Executes non-empty, non-comment script lines in order and stops on failure.
///
/// # Errors
///
/// Returns [`ScriptError::TooManyLines`] after [`MAX_SCRIPT_LINES`] lines or
/// [`ScriptError::CommandFailed`] with the one-based failing line number.
pub fn execute_script(
    script: &str,
    output: &mut dyn CommandOutput,
) -> Result<ScriptReport, ScriptError> {
    let mut commands_executed = 0_usize;
    for (index, line) in script.lines().enumerate() {
        if index >= MAX_SCRIPT_LINES {
            return Err(ScriptError::TooManyLines);
        }
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        execute_line(line, output).map_err(|source| ScriptError::CommandFailed {
            line: index + 1,
            source,
        })?;
        commands_executed += 1;
    }
    Ok(ScriptReport { commands_executed })
}

fn require_no_arguments(arguments: &[&str], usage: &'static str) -> CommandResult {
    if arguments.is_empty() {
        Ok(())
    } else {
        Err(CommandError::new(CommandErrorCode::InvalidArguments, usage))
    }
}

fn help(arguments: &[&str], output: &mut dyn CommandOutput) -> CommandResult {
    if arguments.len() > 1 {
        return Err(CommandError::new(
            CommandErrorCode::InvalidArguments,
            "usage: help [command]",
        ));
    }
    let registry = COMMAND_REGISTRY.lock();
    if let Some(name) = arguments.first() {
        let command = registry.find(name).ok_or_else(|| {
            CommandError::new(CommandErrorCode::NotFound, "command was not found")
        })?;
        output.write_line(command.usage);
        output.write_line(command.description);
        return Ok(());
    }
    for command in registry.commands() {
        output.write_line(&format!("{:<12} {}", command.name, command.description));
    }
    Ok(())
}

fn clear(arguments: &[&str], output: &mut dyn CommandOutput) -> CommandResult {
    require_no_arguments(arguments, "usage: clear")?;
    output.clear();
    Ok(())
}

#[allow(clippy::unnecessary_wraps)]
fn echo(arguments: &[&str], output: &mut dyn CommandOutput) -> CommandResult {
    output.write_line(&arguments.join(" "));
    Ok(())
}

fn version(arguments: &[&str], output: &mut dyn CommandOutput) -> CommandResult {
    require_no_arguments(arguments, "usage: version")?;
    let info = runtime_info().unwrap_or(module_api::RuntimeInfo::DEVELOPMENT);
    output.write_line(&format!(
        "{} {} ({}, {})",
        info.os_name, info.os_version, info.vendor, info.build_profile
    ));
    Ok(())
}

fn modules(arguments: &[&str], output: &mut dyn CommandOutput) -> CommandResult {
    require_no_arguments(arguments, "usage: modules")?;
    let mut registrations = installed_modules().unwrap_or(&[]).to_vec();
    registrations.sort_unstable_by_key(|registration| registration.metadata.name);
    if registrations.is_empty() {
        output.write_line("no runtime module catalog installed");
    } else {
        for registration in registrations {
            let metadata = registration.metadata;
            output.write_line(&format!(
                "{} {} kind={} phase={}",
                metadata.name,
                metadata.version,
                metadata.kind.as_str(),
                metadata.phase.as_str()
            ));
        }
    }
    Ok(())
}

fn shutdown(arguments: &[&str], output: &mut dyn CommandOutput) -> CommandResult {
    require_no_arguments(arguments, "usage: shutdown")?;
    let hook = *SHUTDOWN_HOOK.lock();
    let Some(hook) = hook else {
        return Err(CommandError::new(
            CommandErrorCode::InvalidState,
            "shutdown hook is not installed",
        ));
    };
    output.write_line("shutdown requested");
    hook();
    Ok(())
}

static COMMANDS: [ShellCommand; 6] = [
    ShellCommand {
        name: "clear",
        usage: "clear",
        description: "clear the console",
        handler: clear,
    },
    ShellCommand {
        name: "echo",
        usage: "echo [text...]",
        description: "print text",
        handler: echo,
    },
    ShellCommand {
        name: "help",
        usage: "help [command]",
        description: "list commands or show command help",
        handler: help,
    },
    ShellCommand {
        name: "modules",
        usage: "modules",
        description: "list active modules",
        handler: modules,
    },
    ShellCommand {
        name: "shutdown",
        usage: "shutdown",
        description: "request emulator shutdown",
        handler: shutdown,
    },
    ShellCommand {
        name: "version",
        usage: "version",
        description: "show OS build identity",
        handler: version,
    },
];

fn commands() -> &'static [ShellCommand] {
    &COMMANDS
}

#[allow(clippy::unnecessary_wraps)]
fn init(_context: &module_api::InitializationContext) -> ModuleResult {
    if COMMAND_REGISTRY.lock().is_empty() {
        register_commands(&COMMANDS).map_err(|_| {
            module_api::ModuleError::new(
                module_api::ModuleErrorCode::InitializationFailed,
                "shell command registry initialization failed",
            )
        })?;
    }
    Ok(())
}

pub const REGISTRATION: ModuleRegistration = ModuleRegistration {
    metadata: ModuleMetadata {
        name: "shell",
        version: env!("CARGO_PKG_VERSION"),
        description: "bounded interactive shell with a modular command registry",
        kind: ModuleKind::KernelService,
        dependencies: &["console", "keyboard"],
        optional_dependencies: &[],
        provides: &[Capability::ShellCommands],
        requires: &[Capability::ConsoleOutput, Capability::KeyboardInput],
        phase: InitPhase::UserInterfaceReady,
        configuration_schema: "prompt: non-empty string up to 64 bytes",
    },
    init,
    commands,
};

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::String;

    #[derive(Default)]
    struct Buffer {
        text: String,
        clears: usize,
    }

    impl CommandOutput for Buffer {
        fn write_str(&mut self, text: &str) {
            self.text.push_str(text);
        }

        fn clear(&mut self) {
            self.clears += 1;
            self.text.clear();
        }
    }

    fn install_core() {
        static MODULES: [&ModuleRegistration; 1] = [&REGISTRATION];
        install_commands(&MODULES).unwrap();
    }

    #[test]
    fn tokenizer_supports_quotes_and_escapes() {
        assert_eq!(
            tokenize("echo \"hello world\" one\\ two").unwrap(),
            ["echo", "hello world", "one two"]
        );
        assert_eq!(tokenize("echo \""), Err(TokenizeError::UnterminatedQuote));
        assert_eq!(tokenize("echo \\"), Err(TokenizeError::DanglingEscape));
    }

    #[test]
    fn dispatches_from_registry_and_runs_scripts() {
        install_core();
        let mut output = Buffer::default();
        execute_line("echo \"hello world\"", &mut output).unwrap();
        assert_eq!(output.text, "hello world\n");
        output.text.clear();
        let report = execute_script("# smoke\nversion\necho ok\n", &mut output).unwrap();
        assert_eq!(report.commands_executed, 2);
        assert!(output.text.contains("ok\n"));
    }

    #[test]
    fn line_editor_is_bounded_and_handles_backspace() {
        let mut editor = LineEditor::new();
        assert_eq!(editor.accept_byte(b'a'), Ok(EditAction::Accepted('a')));
        assert_eq!(editor.accept_byte(8), Ok(EditAction::Backspace));
        assert_eq!(
            editor.accept_byte(b'\n'),
            Ok(EditAction::Submit(String::new()))
        );
        for _ in 0..MAX_LINE_BYTES {
            editor.accept_byte(b'x').unwrap();
        }
        assert_eq!(editor.accept_byte(b'x'), Err(EditorError::LineTooLong));
    }

    #[test]
    fn validates_configured_default_command() {
        assert_eq!(
            install_default_command(""),
            Err(ShellInstallError::InvalidDefaultCommand)
        );
        assert_eq!(
            install_default_command("help\nshutdown"),
            Err(ShellInstallError::InvalidDefaultCommand)
        );
        install_default_command("version").unwrap();
        assert_eq!(*CONFIGURED_DEFAULT_COMMAND.lock(), "version");
    }
}
