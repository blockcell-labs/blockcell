use std::ffi::OsStr;
use std::process::Command;

#[cfg(windows)]
pub fn configure(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
pub fn configure(_: &mut Command) {}

pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    configure(&mut command);
    command
}

pub fn async_command(program: impl AsRef<OsStr>) -> tokio::process::Command {
    command(program).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;

    #[test]
    fn child_probe() {
        if std::env::var_os("BLOCKCELL_TEST_BACKGROUND_CHILD").is_none() {
            return;
        }
        #[cfg(windows)]
        assert!(unsafe { windows_sys::Win32::System::Console::GetConsoleWindow() }.is_null());
        let mut input = String::new();
        std::io::stdin().read_line(&mut input).unwrap();
        println!("received:{input}");
        eprintln!("child-stderr");
        std::process::exit(23);
    }

    #[tokio::test]
    async fn background_processes_keep_pipes_and_exit_status() {
        let executable = std::env::current_exe().unwrap();
        let args = ["--exact", "background::tests::child_probe", "--nocapture"];
        let sync = command(&executable)
            .args(args)
            .env("BLOCKCELL_TEST_BACKGROUND_CHILD", "1")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(sync.status.code(), Some(23), "{sync:?}");
        assert!(String::from_utf8_lossy(&sync.stderr).contains("child-stderr"));

        let mut child = async_command(&executable)
            .args(args)
            .env("BLOCKCELL_TEST_BACKGROUND_CHILD", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all("中文\n".as_bytes())
            .await
            .unwrap();
        let output = child.wait_with_output().await.unwrap();
        assert_eq!(output.status.code(), Some(23), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("received:中文"));
        assert!(String::from_utf8_lossy(&output.stderr).contains("child-stderr"));
    }
}
