use super::*;
use std::io::Write;
use std::time::Duration;

fn fixture_start(context: ProcessJobContext<'_>) -> anyhow::Result<JobStart> {
    let path = context.paths.base.join("job-factory.log");
    let mut log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    let entry = match context.entry {
        JobEntry::Interactive => "interactive",
        JobEntry::Gateway => "gateway",
    };
    writeln!(log, "{entry}:{}", context.config.agents.defaults.model)?;
    let mut shutdown = context.shutdown.subscribe();
    let finished = context.paths.base.join("job-finished");
    Ok(JobStart::Started(tokio::spawn(async move {
        let _ = shutdown.recv().await;
        std::fs::write(finished, b"finished").unwrap();
    })))
}

fn fixture(id: &'static str, requires: &'static [&'static str]) -> ProcessJobRegistration {
    ProcessJobRegistration {
        descriptor: Descriptor {
            id,
            scope: Scope::Process,
            requires,
            contributions: &[],
            replacement: None,
        },
        worker_name: id,
        criticality: JobCriticality::Optional,
        excluded_message: "fixture job excluded",
        start: fixture_start,
    }
}

#[tokio::test]
async fn additional_jobs_use_the_same_assembly_for_both_entries() -> anyhow::Result<()> {
    for entry in [JobEntry::Interactive, JobEntry::Gateway] {
        let directory = tempfile::tempdir()?;
        let paths = Paths::with_base(directory.path().to_owned());
        let mut config = Config::default();
        config.agents.defaults.model = "fixture-model".to_owned();
        let host = HostPluginPlan::all_compiled()?;
        let (shutdown, _) = broadcast::channel(1);
        let registrations = [
            fixture("fixture.consumer", &["fixture.base"]),
            fixture("fixture.base", &[]),
        ];
        let selected = BTreeSet::from(["fixture.consumer", "fixture.base"]);
        let mut tracked = Vec::new();
        start_registered_jobs(
            &registrations,
            &selected,
            ProcessJobContext {
                inbound: None,
                host: &host,
                config: &config,
                paths: &paths,
                pool: None,
                shutdown: &shutdown,
                entry,
            },
            |job, handle| tracked.push((job.worker_name, handle)),
        )?;
        assert_eq!(
            tracked.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
            ["fixture.base", "fixture.consumer"]
        );
        assert_eq!(shutdown.receiver_count(), 2);
        let expected = match entry {
            JobEntry::Interactive => "interactive:fixture-model\ninteractive:fixture-model\n",
            JobEntry::Gateway => "gateway:fixture-model\ngateway:fixture-model\n",
        };
        assert_eq!(
            std::fs::read_to_string(paths.base.join("job-factory.log"))?,
            expected
        );
        shutdown.send(())?;
        for (_, handle) in tracked {
            tokio::time::timeout(Duration::from_secs(5), handle).await??;
        }
        assert_eq!(shutdown.receiver_count(), 0);
        assert_eq!(std::fs::read(paths.base.join("job-finished"))?, b"finished");
    }
    Ok(())
}

#[tokio::test]
async fn excluded_or_invalid_jobs_have_no_factories_tasks_or_subscriptions() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let paths = Paths::with_base(directory.path().to_owned());
    let config = Config::default();
    let host = HostPluginPlan::all_compiled()?;
    let (shutdown, _) = broadcast::channel(1);
    let context = ProcessJobContext {
        inbound: None,
        host: &host,
        config: &config,
        paths: &paths,
        pool: None,
        shutdown: &shutdown,
        entry: JobEntry::Gateway,
    };
    let registrations = [
        fixture("fixture.base", &[]),
        fixture("fixture.consumer", &["fixture.base"]),
    ];
    start_registered_jobs(&registrations, &BTreeSet::new(), context, |_, _| {
        panic!("excluded job started")
    })?;
    for selected in [
        BTreeSet::from(["fixture.consumer"]),
        BTreeSet::from(["fixture.unknown"]),
    ] {
        assert!(
            start_registered_jobs(&registrations, &selected, context, |_, _| panic!(
                "invalid job started"
            ))
            .is_err()
        );
    }
    assert!(!paths.base.join("job-factory.log").exists());
    assert_eq!(shutdown.receiver_count(), 0);
    Ok(())
}

#[tokio::test]
async fn skipped_prerequisite_blocks_only_its_dependency_chain() -> anyhow::Result<()> {
    for entry in [JobEntry::Interactive, JobEntry::Gateway] {
        for unavailable in [false, true] {
            let directory = tempfile::tempdir()?;
            let paths = Paths::with_base(directory.path().to_owned());
            let host = HostPluginPlan::all_compiled()?;
            let config = Config::default();
            let (shutdown, _) = broadcast::channel(1);
            let mut base = fixture("fixture.base", &[]);
            base.start = if unavailable {
                |_| Ok(JobStart::Unavailable)
            } else {
                |_| Ok(JobStart::Disabled)
            };
            let mut direct = fixture("fixture.direct", &["fixture.ready", "fixture.base"]);
            direct.start = |_| panic!("one missing prerequisite must block the factory");
            let mut indirect = fixture("fixture.indirect", &["fixture.direct"]);
            indirect.start = |_| panic!("a blocked prerequisite must block its dependents");
            let jobs = [
                indirect,
                direct,
                base,
                fixture("fixture.ready", &[]),
                fixture("fixture.unrelated", &[]),
            ];
            let selected = jobs.iter().map(|job| job.descriptor.id).collect();
            let mut tracked = Vec::new();
            start_registered_jobs(
                &jobs,
                &selected,
                ProcessJobContext {
                    inbound: None,
                    host: &host,
                    config: &config,
                    paths: &paths,
                    pool: None,
                    shutdown: &shutdown,
                    entry,
                },
                |job, handle| tracked.push((job.worker_name, handle)),
            )?;
            assert_eq!(
                tracked
                    .iter()
                    .map(|(name, _)| *name)
                    .collect::<BTreeSet<_>>(),
                BTreeSet::from(["fixture.ready", "fixture.unrelated"])
            );
            assert_eq!(shutdown.send(())?, 2);
            for (_, handle) in tracked {
                tokio::time::timeout(Duration::from_secs(5), handle).await??;
            }
            assert_eq!(shutdown.receiver_count(), 0);
        }
    }
    Ok(())
}

#[tokio::test]
async fn second_factory_failure_leaves_first_worker_owned_for_rollback() -> anyhow::Result<()> {
    for entry in [JobEntry::Interactive, JobEntry::Gateway] {
        let directory = tempfile::tempdir()?;
        let paths = Paths::with_base(directory.path().to_owned());
        let host = HostPluginPlan::all_compiled()?;
        let config = Config::default();
        let (shutdown, _) = broadcast::channel(1);
        let mut second = fixture("fixture.second", &["fixture.first"]);
        second.worker_name = "failing-worker";
        second.start = |context| {
            assert!(context.paths.base.join("first-attached").exists());
            anyhow::bail!("fixture startup failure")
        };
        let mut third = fixture("fixture.third", &["fixture.second"]);
        third.start = |_| panic!("startup must stop at the first failure");
        let mut tracked = Vec::new();
        let error = start_registered_jobs(
            &[third, second, fixture("fixture.first", &[])],
            &BTreeSet::from(["fixture.first", "fixture.second", "fixture.third"]),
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
                assert_eq!(job.worker_name, "fixture.first");
                tracked.push(handle);
                std::fs::write(paths.base.join("first-attached"), b"owned").unwrap();
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("failing-worker"));
        assert_eq!(error.root_cause().to_string(), "fixture startup failure");
        assert_eq!(tracked.len(), 1);
        assert_eq!(shutdown.send(())?, 1);
        tokio::time::timeout(Duration::from_secs(5), tracked.pop().unwrap()).await??;
        assert_eq!(shutdown.receiver_count(), 0);
        assert_eq!(std::fs::read(paths.base.join("job-finished"))?, b"finished");
    }
    Ok(())
}

#[test]
fn disabled_and_unavailable_jobs_are_nonfatal_and_untracked() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let paths = Paths::with_base(directory.path().to_owned());
    let host = HostPluginPlan::all_compiled()?;
    let config = Config::default();
    let (shutdown, _) = broadcast::channel(1);
    let mut disabled = fixture("fixture.disabled", &[]);
    disabled.start = |context| {
        std::fs::write(context.paths.base.join("disabled"), b"")?;
        Ok(JobStart::Disabled)
    };
    let mut unavailable = fixture("fixture.unavailable", &[]);
    unavailable.start = |context| {
        std::fs::write(context.paths.base.join("unavailable"), b"")?;
        Ok(JobStart::Unavailable)
    };
    start_registered_jobs(
        &[disabled, unavailable],
        &BTreeSet::from(["fixture.disabled", "fixture.unavailable"]),
        ProcessJobContext {
            inbound: None,
            host: &host,
            config: &config,
            paths: &paths,
            pool: None,
            shutdown: &shutdown,
            entry: JobEntry::Gateway,
        },
        |_, _| panic!("skipped jobs cannot attach a worker"),
    )?;
    assert!(paths.base.join("disabled").exists());
    assert!(paths.base.join("unavailable").exists());
    assert_eq!(shutdown.receiver_count(), 0);
    Ok(())
}

#[test]
fn disabled_dream_does_not_attach_a_critical_worker_in_either_entry() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let paths = Paths::with_base(directory.path().to_owned());
    let mut config = Config::default();
    config.memory.memory_system.layer6.enabled = false;
    let host = HostPluginPlan::all_compiled()?;
    let (shutdown, _) = broadcast::channel(1);
    let dream = PROCESS_JOBS
        .iter()
        .find(|job| job.descriptor.id == DREAM_DESCRIPTOR.id)
        .expect("Dream registration");
    assert!(matches!(dream.criticality, JobCriticality::Critical));
    for entry in [JobEntry::Interactive, JobEntry::Gateway] {
        start_registered_jobs(
            std::slice::from_ref(dream),
            &BTreeSet::from([DREAM_DESCRIPTOR.id]),
            ProcessJobContext {
                inbound: None,
                host: &host,
                config: &config,
                paths: &paths,
                pool: None,
                shutdown: &shutdown,
                entry,
            },
            |_, _| panic!("disabled Dream must not be attached"),
        )?;
        assert_eq!(shutdown.receiver_count(), 0);
    }
    Ok(())
}

#[test]
fn production_process_directory_matches_the_host_plan() -> anyhow::Result<()> {
    let host = HostPluginPlan::all_compiled()?;
    assert_eq!(
        selected_job_ids(&host),
        PROCESS_JOBS.iter().map(|job| job.descriptor.id).collect()
    );
    let channels: Vec<_> = blockcell_channels::compiled_channel_plugins()
        .map(|info| info.id)
        .collect();
    let channels_only = HostPluginPlan::compile(
        crate::commands::plugin_plan::Selection {
            only: Some(&channels),
            exclude: &[],
        },
        Default::default(),
    )?;
    assert!(selected_job_ids(&channels_only).is_empty());
    for job in PROCESS_JOBS {
        assert_eq!(job.descriptor.scope, Scope::Process);
    }
    Ok(())
}

#[tokio::test]
async fn excluded_agent_jobs_do_not_open_workflow_stores() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let paths = Paths::with_base(root.path().to_owned());
    let plan = HostPluginPlan::all_compiled()?.agent(
        "support",
        crate::commands::plugin_plan::Selection {
            only: Some(&[]),
            exclude: &[],
        },
    )?;
    let jobs = super::super::runtime_evolution::AgentWorkflows::open(
        &plan,
        &Config::default(),
        &paths,
        &ProviderPool::from_entries(vec![]),
        "support",
    )
    .await?;
    let (shutdown, _) = broadcast::channel(1);
    jobs.start("support", &shutdown, |name, _| {
        panic!("excluded job started: {name}")
    });
    assert!(!paths.evolution_workflow_db().exists());
    assert!(!paths.skill_evolution_workflow_db().exists());
    Ok(())
}
