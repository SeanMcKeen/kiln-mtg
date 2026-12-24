//! Trusted application-supplied launcher. Discovery metadata never supplies
//! an executable path, shell fragment or arguments for process creation.
use crate::{Client, Error, Result, local};
use std::{
    ffi::OsString,
    fs,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Debug, Clone)]
pub struct ServiceLauncher {
    executable: PathBuf,
    arguments: Vec<OsString>,
}
impl ServiceLauncher {
    pub fn kiln(
        executable: &Path,
        workspace: &Path,
        extra_arguments: Vec<OsString>,
    ) -> Result<Self> {
        let executable = fs::canonicalize(executable)?;
        fs::create_dir_all(workspace)?;
        let root = fs::canonicalize(workspace)?;
        let mut arguments = vec![
            OsString::from("service"),
            OsString::from("start"),
            OsString::from("--workspace"),
            root.into_os_string(),
        ];
        arguments.extend(extra_arguments);
        Ok(Self {
            executable,
            arguments,
        })
    }
    pub(crate) fn connect(&self, workspace: &Path, name: &str) -> Result<Client> {
        let metadata = workspace.join(".kiln");
        local::ensure_private_directory(&metadata)?;
        let log_path = metadata.join("service-launch.log");
        let log = local::private_append_log(&log_path)?;
        let child = Command::new(&self.executable)
            .args(&self.arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(log))
            .process_group(0)
            .spawn()?;
        let mut child = Reap(Some(child));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match Client::connect_timeout(workspace, name, Duration::from_millis(250)) {
                Ok(client) => return Ok(client),
                Err(error) if error.is_transport_unavailable() => {}
                Err(error) => return Err(error),
            }
            // Reap an exited launcher; a competing launcher can still own the
            // successful service, so connection readiness remains authoritative.
            let _ = child
                .0
                .as_mut()
                .ok_or_else(|| Error::Invalid("missing launcher child".into()))?
                .try_wait()?;
            if Instant::now() >= deadline {
                return Err(Error::Invalid(format!(
                    "SERVICE_START_FAILED: see {}",
                    log_path.display()
                )));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}
impl Client {
    pub fn connect_or_launch(
        workspace: &Path,
        name: &str,
        launcher: &ServiceLauncher,
    ) -> Result<Self> {
        match Self::connect(workspace, name) {
            Ok(client) => Ok(client),
            Err(error) if error.is_transport_unavailable() => launcher.connect(workspace, name),
            Err(error) => Err(error),
        }
    }
}

struct Reap(Option<Child>);
impl Drop for Reap {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }
}
