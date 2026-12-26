//! Starting an agent: its command, found on the `PATH` the user's shell has.
//!
//! An app started from the Finder or a desktop menu gets a bare `PATH`, without Homebrew,
//! nvm and the like, where agents (and the `node` they run on) usually are. So the login
//! shell is asked for its `PATH`, once.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// How an agent is started.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentCommand {
    /// A program's name or path.
    pub command: String,
    pub args: Vec<String>,
    /// Added to the app's environment.
    pub env: BTreeMap<String, String>,
}

/// The `PATH` agents are started with: the login shell's when the app wasn't started from
/// a terminal (which passes its own on). Asks the shell the first time, which can take a
/// second: call it off the frame.
pub fn search_path() -> &'static OsString {
    static PATH: OnceLock<OsString> = OnceLock::new();
    PATH.get_or_init(|| {
        let own = std::env::var_os("PATH").unwrap_or_default();
        #[cfg(unix)]
        if std::env::var_os("TERM").is_none() {
            match shell_path() {
                Some(path) => return path,
                None => log::warn!("chat: the login shell didn't tell its PATH; using the app's"),
            }
        }
        own
    })
}

/// Asks the login shell for its `PATH`. `env` prints it, so it doesn't matter which shell
/// it is (fish keeps lists, others strings).
#[cfg(unix)]
fn shell_path() -> Option<OsString> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into());
    // Interactive too: many set PATH in .zshrc or .bashrc only.
    let mut child = Command::new(shell)
        .args(["-l", "-i", "-c", "/usr/bin/env"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = out.read_to_end(&mut text);
        let _ = tx.send(text);
    });
    // A startup file may wait for something: give up then.
    let deadline = Instant::now() + Duration::from_secs(8);
    let text = rx.recv_timeout(deadline - Instant::now()).ok();
    let _ = child.kill();
    let _ = child.wait();
    path_in(&String::from_utf8_lossy(&text?))
}

/// `PATH`'s value in the output of `env` (after whatever the startup files printed).
#[cfg_attr(not(unix), allow(dead_code))]
fn path_in(env: &str) -> Option<OsString> {
    env.lines().rev().find_map(|l| l.strip_prefix("PATH=")).filter(|p| !p.is_empty()).map(Into::into)
}

/// The program `command` names: a path as it is, a name from `path`. On Windows also with
/// the endings programs have there (`npx` is `npx.cmd`).
pub fn find_program(command: &str, path: &std::ffi::OsStr) -> Option<PathBuf> {
    let endings: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ".bat", ""] } else { &[""] };
    let with_ending = |base: &Path| {
        endings.iter().find_map(|e| {
            let mut p = base.as_os_str().to_owned();
            p.push(e);
            let p = PathBuf::from(p);
            is_program(&p).then_some(p)
        })
    };
    if Path::new(command).components().count() > 1 {
        return with_ending(Path::new(command));
    }
    std::env::split_paths(path).filter(|d| d.is_absolute()).find_map(|dir| with_ending(&dir.join(command)))
}

fn is_program(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    #[cfg(unix)]
    let runs = std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o111 != 0;
    #[cfg(not(unix))]
    let runs = true;
    meta.is_file() && runs
}

/// A command line split into its words: `"…"` and `'…'` keep spaces, a backslash is an
/// ordinary character (Windows paths).
pub fn split_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    for c in line.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            None if c.is_whitespace() => words.extend(word.take()),
            _ => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

/// The words as a line [`split_words`] splits again.
pub fn join_words(words: &[String]) -> String {
    let quoted = |w: &String| match w {
        w if w.contains('"') => format!("'{w}'"),
        w if w.is_empty() || w.contains(char::is_whitespace) || w.contains('\'') => format!("\"{w}\""),
        w => w.clone(),
    };
    words.iter().map(quoted).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_split_and_join() {
        let words = split_words(r#"  -y "my dir/x" 'say "hi"' C:\tools\a.exe "" "#);
        assert_eq!(words, ["-y", "my dir/x", "say \"hi\"", r"C:\tools\a.exe", ""]);
        assert_eq!(split_words(&join_words(&words)), words);
        assert!(split_words(" ").is_empty());
    }

    #[test]
    fn the_path_comes_after_what_startup_files_print() {
        let env = "Welcome!\nPATH=/wrong\nHOME=/h\nPATH=/opt/homebrew/bin:/usr/bin\nTERM=x\n";
        assert_eq!(path_in(env), Some("/opt/homebrew/bin:/usr/bin".into()));
        assert_eq!(path_in("PATH=\nMANPATH=/x"), None);
    }

    #[test]
    fn programs_are_found_on_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let name = if cfg!(windows) { "agent.cmd" } else { "agent" };
        let file = dir.path().join(name);
        std::fs::write(&file, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(find_program("agent", dir.path().as_os_str()), None, "not executable");
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = std::env::join_paths([Path::new("/no-such-dir"), dir.path()]).unwrap();
        assert_eq!(find_program("agent", &path), Some(file.clone()));
        assert_eq!(find_program(&dir.path().join("agent").display().to_string(), "".as_ref()), Some(file));
        assert_eq!(find_program("other", &path), None);
    }

    #[cfg(unix)]
    #[test]
    fn the_login_shell_tells_its_path() {
        assert!(shell_path().is_some_and(|p| std::env::split_paths(&p).any(|d| d == Path::new("/usr/bin"))));
    }
}
