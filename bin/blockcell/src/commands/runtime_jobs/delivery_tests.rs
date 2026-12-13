//! A new registration uses both production job-entry adapters, without editing
//! the Agent loop. The isolated-source drill adds it to the real static list.
use super::*;
use std::io::Write;
use std::time::Duration;

fn start_probe(context: ProcessJobContext<'_>) -> anyhow::Result<JobStart> {
    let path = context.paths.base.join("delivery-job.log");
    let entry = match context.entry {
        JobEntry::Interactive => "interactive",
        JobEntry::Gateway => "gateway",
    };
    writeln!(
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)?,
        "start:{entry}"
    )?;
    let mut shutdown = context.shutdown.subscribe();
    Ok(JobStart::Started(tokio::spawn(async move {
        let _ = shutdown.recv().await;
        writeln!(
            std::fs::OpenOptions::new().append(true).open(path).unwrap(),
            "stop:{entry}"
        )
        .unwrap();
    })))
}

fn registration() -> ProcessJobRegistration {
    ProcessJobRegistration {
        descriptor: Descriptor {
            id: "job.delivery_probe",
            scope: Scope::Process,
            requires: &[],
            contributions: &[Contribution::Port("delivery.probe")],
            replacement: None,
        },
        worker_name: "delivery-probe",
        criticality: JobCriticality::Optional,
        excluded_message: "delivery probe excluded",
        start: start_probe,
    }
}

#[tokio::test]
async fn extension_job_has_one_owner_and_shutdown_per_entry_and_restart() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let paths = Paths::with_base(temp.path().to_owned());
    let host = HostPluginPlan::all_compiled()?;
    let config = Config::default();
    let (shutdown, _) = broadcast::channel(1);
    for entry in [JobEntry::Interactive, JobEntry::Gateway, JobEntry::Gateway] {
        let mut handles = Vec::new();
        start_registered_jobs(
            &[registration()],
            &BTreeSet::from(["job.delivery_probe"]),
            ProcessJobContext {
                inbound: None,
                host: &host,
                config: &config,
                paths: &paths,
                pool: None,
                shutdown: &shutdown,
                entry,
            },
            |job, handle| {
                assert_eq!(job.worker_name, "delivery-probe");
                handles.push(handle);
            },
        )?;
        assert_eq!(handles.len(), 1);
        assert_eq!(shutdown.receiver_count(), 1);
        shutdown.send(())?;
        tokio::time::timeout(Duration::from_secs(5), handles.pop().unwrap()).await??;
        assert_eq!(shutdown.receiver_count(), 0);
    }
    assert_eq!(std::fs::read_to_string(paths.base.join("delivery-job.log"))?,
        "start:interactive\nstop:interactive\nstart:gateway\nstop:gateway\nstart:gateway\nstop:gateway\n");
    Ok(())
}

#[tokio::test]
async fn excluded_extension_has_no_factory_file_or_shutdown_receiver() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let paths = Paths::with_base(temp.path().to_owned());
    let host = HostPluginPlan::all_compiled()?;
    let config = Config::default();
    let (shutdown, _) = broadcast::channel(1);
    start_registered_jobs(
        &[registration()],
        &BTreeSet::new(),
        ProcessJobContext {
            inbound: None,
            host: &host,
            config: &config,
            paths: &paths,
            pool: None,
            shutdown: &shutdown,
            entry: JobEntry::Gateway,
        },
        |_, _| panic!("excluded extension must not attach a worker"),
    )?;
    assert_eq!(shutdown.receiver_count(), 0);
    assert!(!paths.base.join("delivery-job.log").exists());
    Ok(())
}
