use super::*;
use crate::plugin::Scope;
use plugins::{resolve_selection, JOB_DREAM, PUBLIC_PLUGINS, TOOLS_DATA};
use std::collections::BTreeSet;

#[test]
fn public_plugin_ids_keep_their_names_order_and_scopes() {
    assert_eq!((TOOLS_DATA, JOB_DREAM), ("tools.data", "job.dream"));
    assert_eq!(
        &PUBLIC_PLUGINS[..2],
        &[(TOOLS_DATA, Scope::Agent), (JOB_DREAM, Scope::Process)]
    );
}

#[test]
fn channel_plugins_are_process_only_and_checked_before_build_selection() {
    validate_config_json5_str("{plugins:{only:['channel.telegram'],exclude:['channel.qq']}}")
        .unwrap();
    for (raw, reason) in [
        ("{plugins:{only:['channel.invalid']}}", "unknown plugin"),
        (
            "{plugins:{only:['channel.qq'],exclude:['channel.qq']}}",
            "both only and exclude",
        ),
        (
            "{agents:{defaults:{plugins:{exclude:['channel.qq']}}}}",
            "process plugin",
        ),
        (
            "{agents:{list:[{id:'support',plugins:{only:['channel.qq']}}]}}",
            "process plugin",
        ),
    ] {
        let error = validate_config_json5_str(raw).expect_err(raw).to_string();
        assert!(error.contains(reason), "{error}");
    }
}

#[test]
fn shared_selection_respects_catalog_scope_availability_and_parent() {
    let catalog = [
        (1, "local", Scope::Agent),
        (2, "global", Scope::Process),
        (3, "missing", Scope::Agent),
        (4, "disabled", Scope::Agent),
    ];
    let available = BTreeSet::from([1, 2, 4]);
    let parent = BTreeSet::from([1, 2]);
    let resolve = |only: Option<&[&str]>, exclude: &[&str]| {
        resolve_selection(
            only,
            exclude,
            "custom",
            Scope::Agent,
            &catalog,
            &available,
            &parent,
        )
    };
    assert_eq!(resolve(None, &["disabled"]).unwrap(), BTreeSet::from([1]));
    assert!(resolve(Some(&[]), &[]).unwrap().is_empty());
    for (name, reason) in [
        ("unknown", "unknown plugin 'unknown'"),
        ("missing", "plugin 'missing' is unavailable in this build"),
        (
            "global",
            "'global' is a process plugin, not an agent plugin",
        ),
        ("disabled", "'disabled' is disabled by the parent plan"),
        ("local", "duplicate plugin 'local'"),
    ] {
        let error = resolve(Some(&["local", name]), &[]).unwrap_err();
        assert_eq!(error.to_string(), format!("custom.only[1]: {reason}"));
    }
    assert_eq!(
        resolve(None, &["missing"]).unwrap_err().to_string(),
        "custom.exclude[0]: plugin 'missing' is unavailable in this build"
    );
}

#[test]
fn plugin_selection_is_preserved_in_all_config_views() {
    let config = validate_config_json5_str(
        r#"{
      plugins: {exclude:['job.dream']},
      agents: {defaults:{plugins:{exclude:['tools.data']}}, list:[
        {id:'support', plugins:{only:[]}}
      ]}
    }"#,
    )
    .unwrap();
    let value = serde_json::to_value(&config).unwrap();
    assert_eq!(
        value["plugins"]["exclude"],
        serde_json::json!(["job.dream"])
    );
    assert_eq!(
        value["agents"]["defaults"]["plugins"]["exclude"],
        serde_json::json!(["tools.data"])
    );
    assert_eq!(
        value["agents"]["list"][0]["plugins"]["only"],
        serde_json::json!([])
    );
    let resolved = config.config_for_agent("support").unwrap();
    assert_eq!(
        serde_json::to_value(resolved).unwrap()["agents"]["defaults"]["plugins"]["only"],
        serde_json::json!([])
    );
}

#[test]
fn invalid_plugin_selections_fail_the_same_validation_used_by_load_and_save() {
    for (raw, location) in [
        (
            r#"{plugins:{exclude:['not.a.plugin']}}"#,
            "plugins.exclude[0]",
        ),
        (
            r#"{plugins:{exclude:['tools.data','tools.data']}}"#,
            "plugins.exclude[1]",
        ),
        (
            r#"{plugins:{only:['tools.data'],exclude:['tools.data']}}"#,
            "plugins.exclude[0]",
        ),
        (
            r#"{agents:{defaults:{plugins:{exclude:['job.dream']}}}}"#,
            "agents.defaults.plugins.exclude[0]",
        ),
        (
            r#"{plugins:{exclude:['tools.data']},agents:{list:[{id:'support',plugins:{only:['tools.data']}}]}}"#,
            "agents.list[support].plugins.only[0]",
        ),
    ] {
        let error = validate_config_json5_str(raw).expect_err(raw).to_string();
        assert!(error.contains(location), "{raw}: {error}");
    }
}

#[test]
fn legacy_config_has_no_explicit_plugin_restrictions() {
    let config = validate_config_json5_str("{}").unwrap();
    let value = serde_json::to_value(config).unwrap();
    assert!(value.get("plugins").is_none());
}
